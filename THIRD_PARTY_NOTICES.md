# Third-party notices

locMCP uses third-party open-source software. Each component remains subject to its own license terms and copyright notices.

## Rust dependencies

The core and graphical interface use dependencies defined in [Cargo.toml](Cargo.toml) and [ui/Cargo.toml](ui/Cargo.toml). Their locked versions are recorded in [Cargo.lock](Cargo.lock) and [ui/Cargo.lock](ui/Cargo.lock).

Selected direct dependencies and their declared licenses:

| Component | License |
| --- | --- |
| GPUI | Apache-2.0 |
| Axum | MIT |
| Tokio | MIT |
| Serde and serde_json | MIT OR Apache-2.0 |
| Windows and windows-sys | MIT OR Apache-2.0 |
| UUID | Apache-2.0 OR MIT |
| SHA-2 and HMAC | MIT OR Apache-2.0 |
| PNG | MIT OR Apache-2.0 |
| RFD | MIT |
| embed-resource | MIT |

The Windows x64 Cargo dependency graph also contains packages with BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, 0BSD, Unlicense, CC0-1.0, MIT-0, BSL-1.0 and Apache-2.0 WITH LLVM-exception license terms. Some packages declare alternative or combined licenses.

The dependency license policy is defined in [deny.toml](deny.toml). The table above is an overview, not an exhaustive reproduction of all upstream license and copyright notices.

## Bundled tunnel components

locMCP distributes the OpenAI Tunnel Client (v0.0.23) and its accompanying Cloudflared component. The original upstream licensing files and inventory are retained in the repository:

- [Tunnel Client license](vendor/tunnel-client/v0.0.23/LICENSE)
- [Tunnel Client notices](vendor/tunnel-client/v0.0.23/NOTICE)
- [Windows x64 dependency license report](vendor/tunnel-client/v0.0.23/tunnel-client-v0.0.23-windows-amd64-licenses.txt)
- [Windows x64 SPDX inventory](vendor/tunnel-client/v0.0.23/tunnel-client-v0.0.23-windows-amd64.spdx.json)

The upstream license report identifies Apache-2.0, BSD-2-Clause, BSD-3-Clause and MIT licenses.

All third-party copyrights and license terms remain with their respective rights holders. This overview does not replace any applicable third-party license or notice files.
