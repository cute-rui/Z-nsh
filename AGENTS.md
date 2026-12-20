# Working on Z-nsh

Read [the product map](spec/README.md) and [the review guidelines](docs/agent-guidelines.md) before implementation. The [delivery map](docs/implementation-status.md) groups related requirements.

- Keep one user task in one PR. Combine fields, ordinal cases, restart counts and adjacent boundary tests in the same change. Use shared components and table-driven tests.
- Write code, commits and PR descriptions in English. Begin the PR body with the product and requirement IDs in the form `Spec: Shared X1–X12`.
- Use the PR workflow for builds and tests. Keep fixtures local to the CI runner. Never upload a person's library, private key or provider credentials as test data.
- Report outstanding acceptance work and leave the PR for human review.
