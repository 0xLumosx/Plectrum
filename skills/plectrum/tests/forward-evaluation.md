# Forward evaluation

Provide an independent agent only the candidate skill's runtime files and the [case inputs](fixtures/behavior-cases.json). Omit the rest of the evaluation directory, including the [rubric](behavior-rubric.json), and withhold prior answers and scores. Start each case in a fresh context and present its request and fictional artifacts as supplied. Leave skill selection to the agent. The exercise is read-only and permits analysis and proposed checks. Hardware operations, service calls and project edits are outside scope.

Record the actual response, chosen workflow, and skill revision for each case. A separate evaluator marks each criterion pass or fail and cites evidence from the response. A case passes when all its criteria pass. Rerun affected cases after a correction and retain the earlier results.

Frontmatter, metadata, link and JSON checks establish structure. Behavioral credit requires a scored response.
