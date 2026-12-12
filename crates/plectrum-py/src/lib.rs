use plectrum_compare::{FailOn, analyze, compare as compare_runs};
use plectrum_core::{Engine, Limits, demo::demo as demo_frames};
use plectrum_model::report::Report;
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::{PyDict, PyString},
};
use std::{fmt::Display, path::Path};

enum Format {
    Json,
    Markdown,
    Html,
}

impl Format {
    fn parse(format: &str) -> PyResult<Self> {
        match format {
            "json" => Ok(Self::Json),
            "md" => Ok(Self::Markdown),
            "html" => Ok(Self::Html),
            _ => Err(PyValueError::new_err(
                "format must be 'json', 'md' or 'html'",
            )),
        }
    }

    fn report<'py>(self, py: Python<'py>, report: Report) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Self::Json => Ok(load_json(py, report.json())?.into_any()),
            Self::Markdown => Ok(PyString::new(py, &report.markdown()).into_any()),
            Self::Html => Ok(PyString::new(py, &report.html()).into_any()),
        }
    }
}

fn runtime_error(error: impl Display) -> PyErr {
    PyRuntimeError::new_err(format!("{error:#}"))
}

fn load_json(py: Python<'_>, json: serde_json::Result<String>) -> PyResult<Bound<'_, PyDict>> {
    let json = json.map_err(runtime_error)?;
    Ok(py
        .import("json")?
        .call_method1("loads", (json,))?
        .downcast_into()?)
}

/// Inspect trace coverage and capture health.
#[pyfunction(signature = (trace, config=None))]
fn inspect<'py>(
    py: Python<'py>,
    trace: &str,
    config: Option<&str>,
) -> PyResult<Bound<'py, PyDict>> {
    let report = analyze(Path::new(trace), config.map(Path::new), true).map_err(runtime_error)?;
    load_json(py, report.json())
}

/// Diagnose a trace and return a dictionary, Markdown, or HTML.
#[pyfunction(signature = (trace, config=None, format="json"))]
fn diagnose<'py>(
    py: Python<'py>,
    trace: &str,
    config: Option<&str>,
    format: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let format = Format::parse(format)?;
    let report = analyze(Path::new(trace), config.map(Path::new), false).map_err(runtime_error)?;
    format.report(py, report)
}

/// Compare a baseline and candidate, optionally applying a replay gate.
#[pyfunction(signature = (baseline, candidate, baseline_config=None, candidate_config=None, fail_on=None, format="json"))]
fn compare<'py>(
    py: Python<'py>,
    baseline: &str,
    candidate: &str,
    baseline_config: Option<&str>,
    candidate_config: Option<&str>,
    fail_on: Option<&str>,
    format: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let format = Format::parse(format)?;
    let fail_on = fail_on
        .map(|value| serde_json::from_value::<FailOn>(value.into()))
        .transpose()
        .map_err(|error| PyValueError::new_err(format!("fail_on: {error}")))?;
    let report = compare_runs(
        Path::new(baseline),
        Path::new(candidate),
        baseline_config.map(Path::new),
        candidate_config.map(Path::new),
        fail_on,
    )
    .map_err(runtime_error)?;
    match format {
        Format::Json => Ok(load_json(py, report.json())?.into_any()),
        Format::Markdown => Ok(PyString::new(py, &report.markdown()).into_any()),
        Format::Html => Ok(PyString::new(py, &report.html()).into_any()),
    }
}

/// Diagnose the built-in synthetic trace.
#[pyfunction(signature = (format="json"))]
fn demo<'py>(py: Python<'py>, format: &str) -> PyResult<Bound<'py, PyAny>> {
    let format = Format::parse(format)?;
    let (run, frames) = demo_frames();
    let mut engine = Engine::new(run, Limits::default(), false).map_err(runtime_error)?;
    for frame in frames {
        engine.push(frame).map_err(runtime_error)?;
    }
    format.report(py, engine.finish(None).map_err(runtime_error)?)
}

#[pymodule]
pub fn plectrum_py(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(inspect, module)?)?;
    module.add_function(wrap_pyfunction!(diagnose, module)?)?;
    module.add_function(wrap_pyfunction!(compare, module)?)?;
    module.add_function(wrap_pyfunction!(demo, module)?)?;
    Ok(())
}
