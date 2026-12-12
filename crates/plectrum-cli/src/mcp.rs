//! Local MCP over stdio. Stdout is reserved for one flushed JSON-RPC reply per line.
use super::{CompareArgs, Output, TraceArgs};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn tools() -> Value {
    let path = json!({"type":"string","minLength":1});
    let format = json!({"type":"string","enum":["json","md","html"],"default":"json"});
    let trials = json!({"type":"array","items":path});
    json!({"tools":[
        {
            "name":"plectrum_inspect",
            "description":"Inspect a local MCAP, CSV or JSONL trace and its capture coverage.",
            "inputSchema":{
                "type":"object","required":["trace"],"additionalProperties":false,
                "properties":{"trace":path,"config":path,"format":format}
            }
        },
        {
            "name":"plectrum_diagnose",
            "description":"Diagnose a local trace and report task metrics and deviation evidence.",
            "inputSchema":{
                "type":"object","required":["trace"],"additionalProperties":false,
                "properties":{"trace":path,"config":path,"format":format,"foxglove_overlay":path}
            }
        },
        {
            "name":"plectrum_compare",
            "description":"Compare local traces or JSON trial manifests and evaluate an optional CI gate.",
            "inputSchema":{
                "type":"object","required":["baseline","candidate"],"additionalProperties":false,
                "properties":{
                    "baseline":path,"candidate":path,"baseline_config":path,"candidate_config":path,
                    "baseline_trial":trials,"candidate_trial":trials,
                    "min_trials":{"type":"integer","minimum":2,"default":super::default_min_trials()},
                    "fail_on":{"type":"string","enum":["regression","coverage_drop","new_hard_violation","inconclusive"]},
                    "format":format
                }
            }
        }
    ]})
}

fn call(params: &mut Value) -> Result<(String, bool)> {
    let name = params["name"]
        .as_str()
        .context("missing tool name")?
        .to_owned();
    let mut args = params["arguments"].take();
    let fields = args
        .as_object_mut()
        .context("expected tool arguments object")?;
    let format = fields
        .remove("format")
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or(Output::Json);
    match name.as_str() {
        "plectrum_inspect" | "plectrum_diagnose" => {
            let overlay: Option<std::path::PathBuf> = if name == "plectrum_diagnose" {
                fields
                    .remove("foxglove_overlay")
                    .map(serde_json::from_value)
                    .transpose()?
            } else {
                None
            };
            let input: TraceArgs = serde_json::from_value(args)?;
            Ok((
                input.run(name == "plectrum_inspect", format, overlay.as_deref())?,
                false,
            ))
        }
        "plectrum_compare" => {
            let input: CompareArgs = serde_json::from_value(args)?;
            let report = input.run()?;
            Ok((format.comparison(&report)?, report.gate_failed))
        }
        _ => bail!("unknown tool {name}"),
    }
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn respond(mut req: Value) -> Option<Value> {
    if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
        return Some(error(&Value::Null, -32600, "Invalid Request"));
    }
    // Notifications (including notifications/initialized) never get a response.
    let id = req.get("id")?.clone();
    let result = match req["method"].as_str().unwrap() {
        "initialize" => {
            let version = req["params"]["protocolVersion"]
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                    )
                })
                .unwrap_or("2025-11-25");
            json!({
                "protocolVersion": version, "capabilities":{"tools":{}},
                "serverInfo":{"name":"plectrum","version":env!("CARGO_PKG_VERSION")}
            })
        }
        "ping" => json!({}),
        "tools/list" => tools(),
        "tools/call" => {
            let (text, failed) =
                call(&mut req["params"]).unwrap_or_else(|e| (format!("{e:#}"), true));
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => return Some(error(&id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    loop {
        if input.read_until(b'\n', &mut buf)? == 0 {
            return Ok(None);
        }
        if !buf.trim_ascii().is_empty() {
            break;
        }
        buf.clear();
    }
    if let Some((key, value)) = String::from_utf8_lossy(&buf).split_once(':')
        && key.trim().eq_ignore_ascii_case("Content-Length")
    {
        let length = value.trim().parse::<u64>();
        loop {
            buf.clear();
            if input.read_until(b'\n', &mut buf)? == 0 || buf.trim_ascii().is_empty() {
                break;
            }
        }
        buf.clear();
        if let Ok(n) = length {
            input.take(n).read_to_end(&mut buf)?;
        }
    }
    Ok(Some(buf))
}

pub(super) fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    while let Some(bytes) = frame(&mut input)? {
        let response = match serde_json::from_slice(&bytes) {
            Ok(request) => respond(request),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(reply) = response {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}
