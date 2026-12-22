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
| zip | MIT |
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

## webpki-roots 1.0.12

The TLS trust anchors distributed through [webpki-roots](https://crates.io/crates/webpki-roots/1.0.12) are provided under CDLA-Permissive-2.0. The full agreement follows.

# Community Data License Agreement - Permissive - Version 2.0

This is the Community Data License Agreement - Permissive, Version
2.0 (the "agreement"). Data Provider(s) and Data Recipient(s) agree
as follows:

## 1. Provision of the Data

1.1. A Data Recipient may use, modify, and share the Data made
available by Data Provider(s) under this agreement if that Data
Recipient follows the terms of this agreement.

1.2. This agreement does not impose any restriction on a Data
Recipient's use, modification, or sharing of any portions of the
Data that are in the public domain or that may be used, modified,
or shared under any other legal exception or limitation.

## 2. Conditions for Sharing Data

2.1. A Data Recipient may share Data, with or without modifications, so
long as the Data Recipient makes available the text of this agreement
with the shared Data.

## 3. No Restrictions on Results

3.1. This agreement does not impose any restriction or obligations
with respect to the use, modification, or sharing of Results.

## 4. No Warranty; Limitation of Liability

4.1. All Data Recipients receive the Data subject to the following
terms:

THE DATA IS PROVIDED ON AN "AS IS" BASIS, WITHOUT REPRESENTATIONS,
WARRANTIES OR CONDITIONS OF ANY KIND, EITHER EXPRESS OR IMPLIED
INCLUDING, WITHOUT LIMITATION, ANY WARRANTIES OR CONDITIONS OF TITLE,
NON-INFRINGEMENT, MERCHANTABILITY OR FITNESS FOR A PARTICULAR PURPOSE.

NO DATA PROVIDER SHALL HAVE ANY LIABILITY FOR ANY DIRECT, INDIRECT,
INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING
WITHOUT LIMITATION LOST PROFITS), HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE DATA OR RESULTS,
EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGES.

## 5. Definitions

5.1. "Data" means the material received by a Data Recipient under
this agreement.

5.2. "Data Provider" means any person who is the source of Data
provided under this agreement and in reliance on a Data Recipient's
agreement to its terms.

5.3. "Data Recipient" means any person who receives Data directly
or indirectly from a Data Provider and agrees to the terms of this
agreement.

5.4. "Results" means any outcome obtained by computational analysis
of Data, including for example machine learning models and models'
insights.
