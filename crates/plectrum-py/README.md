# Plectrum Python SDK

From this directory, run `python -m pip install .` in a virtual environment with a Rust toolchain available. Maturin builds the `plectrum_py` extension for the active Python interpreter. Workspace tests embed Python, so keep the interpreter's development libraries available when running `cargo test --workspace`.

```python
import plectrum_py

health = plectrum_py.inspect("episode.mcap")
report = plectrum_py.diagnose("episode.mcap", config=None, format="json")
comparison = plectrum_py.compare("baseline.mcap", "candidate.mcap", fail_on="regression")
html = plectrum_py.demo(format="html")
```

`inspect`, `diagnose`, `compare`, and `demo` default to a Python `dict` with the same report fields as the CLI. `diagnose`, `compare`, and `demo` also return Markdown with `format="md"` or self-contained offline HTML with `format="html"`, both as Python strings. MCAP recordings may supply the run configuration in the capture. Use `config`, `baseline_config`, or `candidate_config` to supply config file paths.

`compare` supports `regression`, `coverage_drop`, `new_hard_violation`, and `inconclusive` as gate policies. Read `gate_failed` from the comparison dictionary. Invalid formats and policies raise `ValueError`. Trace, configuration, and engine errors raise `RuntimeError`.
