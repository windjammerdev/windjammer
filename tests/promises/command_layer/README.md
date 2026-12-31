Acceptance cases for behavior of the command layer (`src/cli`, `src/linter`) that a mutation run found no test for
(tests/promise_registry_test.rs runs them, scripts/mutants.sh measures them). Where a case checks a count as well as the
findings, the count is the point: it also fails when a finding too many is reported.

--- wj lint: the text scanners skip comments, strings and chars, and only those -------------------------------------
