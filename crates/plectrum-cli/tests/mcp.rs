use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

#[test]
fn stdio_negotiation_all_tools_and_error_recovery() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plectrum"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (send, recv) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            send.send(serde_json::from_str::<Value>(&line.unwrap()).unwrap())
                .unwrap();
        }
    });
    let reply = |id: Value| {
        let v = recv
            .recv_timeout(Duration::from_secs(5))
            .expect("reply before stdin closes");
        assert_eq!(v["jsonrpc"], "2.0");
        assert_eq!(v["id"], id);
        v
    };
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"},"capabilities":{}}});
    writeln!(input, "{init}").unwrap();
    let response = reply(json!(1));
    assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(response["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(response["result"]["serverInfo"]["name"], "plectrum");
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    let list = json!({"jsonrpc":"2.0","id":"list","method":"tools/list"}).to_string();
    write!(
        input,
        "Content-Length: {}\r\nContent-Type: application/json\r\n\r\n{list}",
        list.len()
    )
    .unwrap();
    let response = reply(json!("list"));
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for (tool, name, required) in [
        (&tools[0], "plectrum_inspect", json!(["trace"])),
        (&tools[1], "plectrum_diagnose", json!(["trace"])),
        (
            &tools[2],
            "plectrum_compare",
            json!(["baseline", "candidate"]),
        ),
    ] {
        assert_eq!(tool["name"], name);
        assert_eq!(tool["inputSchema"]["required"], required);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    assert_eq!(
        tools[2]["inputSchema"]["properties"]["fail_on"]["enum"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    for tool in tools {
        assert!(
            tool["inputSchema"]["properties"]["format"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("html"))
        );
    }
    let props = &tools[2]["inputSchema"]["properties"];
    assert_eq!(props["min_trials"]["minimum"], 2);
    assert_eq!(props["min_trials"]["default"], 3);
    for key in ["baseline_trial", "candidate_trial"] {
        assert_eq!(props[key]["type"], "array");
    }
    assert_eq!(
        tools[1]["inputSchema"]["properties"]["foxglove_overlay"]["type"],
        "string"
    );
    let overlay = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("removable-mcp-{}.mcap", std::process::id()));
    let csv = "../plectrum-core/tests/data/trace.csv";
    let cfg = "../plectrum-core/tests/data/run.json";
    for (id, name, arguments) in [
        (3, "plectrum_inspect", json!({"trace":csv})),
        (
            4,
            "plectrum_diagnose",
            json!({"trace":csv,"config":cfg,"format":"json"}),
        ),
        (
            5,
            "plectrum_compare",
            json!({"baseline":csv,"candidate":csv,"baseline_config":cfg,"candidate_config":cfg,"fail_on":"regression"}),
        ),
        (
            6,
            "plectrum_compare",
            json!({"baseline":csv,"candidate":csv,"format":"md"}),
        ),
        (7, "plectrum_diagnose", json!({"trace":"not-present.csv"})),
        (
            8,
            "plectrum_compare",
            json!({"baseline":csv,"candidate":csv,"fail_on":"bad"}),
        ),
        (9, "missing_tool", json!({})),
        (10, "plectrum_diagnose", json!({"trace":csv,"format":"md"})),
        (
            12,
            "plectrum_compare",
            json!({"baseline":csv,"candidate":csv,"baseline_trial":[csv],"candidate_trial":[csv],"min_trials":2,"format":"html","fail_on":"regression"}),
        ),
        (
            13,
            "plectrum_diagnose",
            json!({"trace":csv,"foxglove_overlay":overlay,"format":"html"}),
        ),
        (
            14,
            "plectrum_compare",
            json!({"baseline":csv,"candidate":csv,"min_trials":1}),
        ),
    ] {
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{req}").unwrap();
        let v = reply(json!(id));
        let result = &v["result"];
        assert_eq!(result["content"][0]["type"], "text");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(result["isError"], matches!(id, 7..=9 | 12 | 14), "{text}");
        match id {
            3..=5 => {
                let report: Value = serde_json::from_str(text).unwrap();
                if id == 5 {
                    assert_eq!(report["tier"], "strict_replay");
                    assert_eq!(report["gate_failed"], false);
                } else {
                    assert_eq!(report["coverage"]["targets"], 7);
                    assert_eq!(report["findings"].as_array().unwrap().is_empty(), id == 3);
                }
            }
            6 | 10 => assert!(text.starts_with("# Plectrum")),
            7 => assert!(text.contains("open trace")),
            12 => assert!(
                text.contains("<table>")
                    && text.contains("insufficient independent trials")
                    && text.contains("min_trials=2")
            ),
            13 => {
                assert!(text.contains("<table>"));
                let bytes = std::fs::read(&overlay).unwrap();
                assert_eq!(
                    mcap::Summary::read(&bytes).unwrap().unwrap().channels.len(),
                    2
                );
            }
            14 => assert!(text.contains("min_trials")),
            _ => assert!(!text.is_empty()),
        }
    }
    writeln!(input, "invalid").unwrap();
    assert_eq!(reply(Value::Null)["error"]["code"], -32700);
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":11,"method":"ping"})
    )
    .unwrap();
    assert_eq!(reply(json!(11))["result"], json!({}));
    drop(input);
    assert!(child.wait().unwrap().success());
    reader.join().unwrap();
    assert!(recv.try_recv().is_err());
}
