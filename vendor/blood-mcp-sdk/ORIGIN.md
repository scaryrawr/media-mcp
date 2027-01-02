# Vendored MCP SDK

Source: [`scaryrawr/blood-mcp-sdk`](https://github.com/scaryrawr/blood-mcp-sdk), commit
`ecac420e9be3ceeaeca1d61db9d4c57082ff6659` (the current upstream `main` when vendored).
The upstream MIT `LICENSE` is retained in this directory.

This repository vendors this package because Blood path dependencies must be
workspace members, and the upstream SDK's single YAML call used the pre-0.0.29
parser name. The only source edit is in `src/skills.blood`: `yaml.Doc.parse_with`
became `yaml.Doc.parse`, which is the Blood 0.0.29 API. No SDK behavior or test
was changed.
