# Changelog

## [0.4.1](https://github.com/codasaurus-oss/codasaurus/compare/v0.4.0...v0.4.1) (2026-12-02)


### Features

* **deploy:** SaaS is the default mode; self-hosted is opt-in via CODASAURUS_MODE


## [0.4.0](https://github.com/codasaurus-oss/codasaurus/compare/v0.3.1...v0.4.0) (2026-12-02)


### Features

* **auth:** sign in directly with GitHub; derive roles from GitHub organization membership
* **deploy:** remove ZITADEL from the stack; publish multi-arch container images


## [0.3.1](https://github.com/codasaurus-oss/codasaurus/compare/v0.3.0...v0.3.1) (2026-12-01)


### Bug Fixes

* **auth:** point the login screen at the OIDC endpoints, so GitHub sign-in reports its real state instead of a dead endpoint ([91da034](https://github.com/codasaurus-oss/codasaurus-frontend/commit/91da034))
* **e2e:** mock the OIDC status endpoint in the sign-in specs ([98533d7](https://github.com/codasaurus-oss/codasaurus-frontend/commit/98533d7))


## [0.3.0](https://github.com/codasaurus-oss/codasaurus/compare/v0.2.2...v0.3.0) (2026-12-01)


### Features

* add ZITADEL SaaS onboarding and tenant-scoped LLM credentials ([#84](https://github.com/codasaurus-oss/codasaurus/issues/84)) ([8f1f22d](https://github.com/codasaurus-oss/codasaurus/commit/8f1f22d178da668a95975c7109cd9c06ee9a286e))

## [0.2.2](https://github.com/codasaurus-oss/codasaurus/compare/v0.2.1...v0.2.2) (2026-12-01)


### Bug Fixes

* **release:** build the dashboard into the archive staging directory ([#82](https://github.com/codasaurus-oss/codasaurus/issues/82)) ([bdc7ed5](https://github.com/codasaurus-oss/codasaurus/commit/bdc7ed5b1e2edbf31db061f343ddbad338767888))

## [0.2.1](https://github.com/codasaurus-oss/codasaurus/compare/v0.2.0...v0.2.1) (2026-12-01)


### Bug Fixes

* **release:** correct dashboard folder and checksum file ([#79](https://github.com/codasaurus-oss/codasaurus/issues/79)) ([305fb08](https://github.com/codasaurus-oss/codasaurus/commit/305fb081016e588964c3a2fff3cf3b7b9f4620c0))
* **release:** stage dashboard at the served path ([#81](https://github.com/codasaurus-oss/codasaurus/issues/81)) ([b1bf900](https://github.com/codasaurus-oss/codasaurus/commit/b1bf900d17532fcbbff73f566dd87d665fb568fd))

## [0.2.0](https://github.com/codasaurus-oss/codasaurus/compare/v0.1.0...v0.2.0) (2026-12-01)


### Features

* Add [@codasaurus](https://github.com/codasaurus) retry command ([eb7cf1a](https://github.com/codasaurus-oss/codasaurus/commit/eb7cf1ac089b859f3b48bdf35bf4c629b33fb2a6))
* add correlated observability foundation ([0931487](https://github.com/codasaurus-oss/codasaurus/commit/09314876d7aec56353fdf881f1e55a8bcd368372))
* add GitHub triage and preserve repositories across sync changes ([9d2c69c](https://github.com/codasaurus-oss/codasaurus/commit/9d2c69c7239c43a3bb5bbeb73b38583c6e9a178e))
* Add lockfile_drift and license_drift Tier-1 detectors ([42a250c](https://github.com/codasaurus-oss/codasaurus/commit/42a250c0385cffc97cdeca69113437ee2a66f075))
* align onboarding with LiteLLM discovery ([#55](https://github.com/codasaurus-oss/codasaurus/issues/55)) ([96868eb](https://github.com/codasaurus-oss/codasaurus/commit/96868ebe459bcb1123b7158919a631bba10d226b))
* **api:** add SARIF 2.1.0 export for review findings ([4ae8bc8](https://github.com/codasaurus-oss/codasaurus/commit/4ae8bc8390358f9d7711eca015ea8524c338f8ce))
* **api:** expose learned-rule lifecycle to dashboard ([c5dd4b6](https://github.com/codasaurus-oss/codasaurus/commit/c5dd4b69b15e20c22c9ee190c191802d02d1898f))
* **api:** rate-limit dashboard API and webhook ([b5177f3](https://github.com/codasaurus-oss/codasaurus/commit/b5177f3dd30c2330b730c4eec43ce68cee43a0aa))
* **api:** serve an OpenAPI spec and Swagger UI ([787a0e0](https://github.com/codasaurus-oss/codasaurus/commit/787a0e0b02ef8456e57a49a9908a7b135de3c884))
* authorize dashboard sessions through membership ([5423f05](https://github.com/codasaurus-oss/codasaurus/commit/5423f059a11b7a46b83d817e741c6c9e05b04629))
* baseline finding suppression + quality gates ([e2d0dba](https://github.com/codasaurus-oss/codasaurus/commit/e2d0dbad434872169ac55ab089ad12f312853fb6))
* **bot:** add generate-tests command for uncovered changed functions ([bf53a12](https://github.com/codasaurus-oss/codasaurus/commit/bf53a12341b52959ac298783a65671603e998568))
* **bot:** enforce pre-merge gates, add review memory, dedup inline comments ([50e9661](https://github.com/codasaurus-oss/codasaurus/commit/50e9661b115e3ee701638e675a2648f3f65fc17e))
* **bot:** incremental symbol index on push webhook ([4f4f2b3](https://github.com/codasaurus-oss/codasaurus/commit/4f4f2b3ef7da45c0cfea88335fde56f0baf6c953))
* **bot:** learned-rules wiki with approval gate (Phase 6) ([1d843b6](https://github.com/codasaurus-oss/codasaurus/commit/1d843b6dc3f5995dc4c26a49201feb73c5daaf50))
* **bot:** merge-readiness score (0-5) with hard blockers and soft signals ([e85a97b](https://github.com/codasaurus-oss/codasaurus/commit/e85a97bb9dd8945fa2dc9b2046f40fbeed84e3b0))
* **bot:** natural-language pre-merge checks with offline fail-closed ([d8ea6a1](https://github.com/codasaurus-oss/codasaurus/commit/d8ea6a1c36aa71f3f2533c31d696ec2880da5886))
* **bot:** post LLM auto-fix suggestions as a GitHub review ([0b0be54](https://github.com/codasaurus-oss/codasaurus/commit/0b0be5412307cd5637de52c23658eec72497de2a))
* **branding:** adopt the approved brand pack across served assets ([#75](https://github.com/codasaurus-oss/codasaurus/issues/75)) ([65a7067](https://github.com/codasaurus-oss/codasaurus/commit/65a70678e5a18ba1ce84c6c11a9d2fa08b3a0231))
* **branding:** theme-aware README logos and dark brand assets ([#76](https://github.com/codasaurus-oss/codasaurus/issues/76)) ([b3c8587](https://github.com/codasaurus-oss/codasaurus/commit/b3c8587fa49e3e78c8440be660a9f992409d040b))
* **commands:** trigger on the bare codasaurus word ([#38](https://github.com/codasaurus-oss/codasaurus/issues/38)) ([8731df5](https://github.com/codasaurus-oss/codasaurus/commit/8731df5cc3ea60f11fc681f106bdeab7c1f2ade9))
* confidence score (0-5) on every finding with optional LLM judge ([74d9e5c](https://github.com/codasaurus-oss/codasaurus/commit/74d9e5c0a52e610c8df3578c01c859f9fc8cd0ca))
* **config:** add index semantic and learning keys, drop dead keys ([c7ac14f](https://github.com/codasaurus-oss/codasaurus/commit/c7ac14f8df4015b3b8a6d74ce1f433b0ee2d05f8))
* **dashboard:** add MCP Connectors card to Settings ([ba66b1d](https://github.com/codasaurus-oss/codasaurus/commit/ba66b1de42476b19e732e533b28755d31734ad7e))
* **dashboard:** show finding confidence badge with judge rationale tooltip ([e2b3702](https://github.com/codasaurus-oss/codasaurus/commit/e2b3702a09d7102520c003a1240e65a427a8b0fa))
* **detectors:** flag dependency-confusion in scoped npm deps ([e0da9e2](https://github.com/codasaurus-oss/codasaurus/commit/e0da9e231aa4452e9236c911212939e5d8fdee4d))
* **detectors:** flag function changes without tests ([3386bd2](https://github.com/codasaurus-oss/codasaurus/commit/3386bd2665d1ff0191ffee89d740264a6f5e1793))
* **detectors:** live-verify secrets, downgrade revoked tokens ([8b8e1eb](https://github.com/codasaurus-oss/codasaurus/commit/8b8e1eb6933940b923637931db59f22de9c93ce2))
* **detectors:** OSV import-level reachability (reachable vs manifest_only) ([2161c7f](https://github.com/codasaurus-oss/codasaurus/commit/2161c7f4911af539661e08845320f7219cf48986))
* **detectors:** typosquat warnings for near-miss packages ([b0d11bb](https://github.com/codasaurus-oss/codasaurus/commit/b0d11bba3921c8be76d10ed7088835f2b0f7bcbe))
* **detectors:** version-aware OSV dependency-vuln check ([a2a2a3b](https://github.com/codasaurus-oss/codasaurus/commit/a2a2a3b4ad9fb00983244a7e404ac17d795fcc32))
* enforce delegated dashboard permissions ([e3df732](https://github.com/codasaurus-oss/codasaurus/commit/e3df732bdbd0370401cb0155beb53844b1403c99))
* establish organization schema foundation ([1d1770b](https://github.com/codasaurus-oss/codasaurus/commit/1d1770b8ba9fd5a24ae21b93e3a94a310b771aeb))
* Go module proxy support for hallucinated imports and phantom deps ([b6b2298](https://github.com/codasaurus-oss/codasaurus/commit/b6b22982cccc88717203f222a4781c130886bf9f))
* Go support, lockfile/license drift detectors, retry command, ARM64 release ([ce7c252](https://github.com/codasaurus-oss/codasaurus/commit/ce7c252dfc7abdeb7e7b4977d944899764ca10de))
* harden GitHub onboarding and durable review intake ([4b1c1d9](https://github.com/codasaurus-oss/codasaurus/commit/4b1c1d99ca3cf91053bbb38e75308eef1d6743a9))
* **index:** tree-sitter symbol graph extraction and storage ([2f3daa7](https://github.com/codasaurus-oss/codasaurus/commit/2f3daa7dfce8ad37d6652416da02355486197694))
* **index:** whole-repo callers in impact command and review walkthrough ([adf5fdd](https://github.com/codasaurus-oss/codasaurus/commit/adf5fdd2bfa3079b91e5bec40c31568adef2a505))
* **index:** wire pgvector semantic index into review grounding ([041994e](https://github.com/codasaurus-oss/codasaurus/commit/041994eb16b74628eb85196e7c2d11379b10addc))
* isolate learning feedback by workspace ([7bbfa7c](https://github.com/codasaurus-oss/codasaurus/commit/7bbfa7cbc22d6e024c6364dd44230f2584436ed1))
* learn from review thread resolve/unresolve ([c89ba94](https://github.com/codasaurus-oss/codasaurus/commit/c89ba94c676e76e55a56ee25ee1a5c514833dadd))
* learn from review thread resolve/unresolve ([dc78ae5](https://github.com/codasaurus-oss/codasaurus/commit/dc78ae5fe95d7887ab0c2092c8b3a87c60bec1de))
* make codasaurus a single-checkout monorepo ([#61](https://github.com/codasaurus-oss/codasaurus/issues/61)) ([8012929](https://github.com/codasaurus-oss/codasaurus/commit/8012929f09cf0784662a2624a3fa090c9394ce63))
* **mcp:** add MCP connector support for review LLM tool-calling ([28a5fca](https://github.com/codasaurus-oss/codasaurus/commit/28a5fca15f19a4e99a6b23d17273692af41a103f))
* merge-readiness, pre-merge checks, learned-rules wiki (Phases 4-6) ([b2990ec](https://github.com/codasaurus-oss/codasaurus/commit/b2990ecb40fbbed310814aec96831e0e93eb1ad0))
* resolve repository policy from organization defaults ([697b965](https://github.com/codasaurus-oss/codasaurus/commit/697b9659a3ae396b5feed010b1e6ead291042e5b))
* retain policy revisions for reviews ([4b939ae](https://github.com/codasaurus-oss/codasaurus/commit/4b939ae3f57e430223a0923cfb49a6f7d9e91495))
* revoke provider sessions through OIDC back-channel logout ([60d4e09](https://github.com/codasaurus-oss/codasaurus/commit/60d4e09f5c313652eb844b354804b1956b9f4ec2))
* revoke sessions from signed ZITADEL lifecycle events ([d3d4b99](https://github.com/codasaurus-oss/codasaurus/commit/d3d4b9915f0aa33279d6a17822ff629e1c8b5f48))
* scope dashboard resources to organization membership ([eb3ae03](https://github.com/codasaurus-oss/codasaurus/commit/eb3ae03bb8002d355b4dad82b9f032be02914369))
* scope repository indexes to workspaces ([6e7b9c4](https://github.com/codasaurus-oss/codasaurus/commit/6e7b9c404230bccff433073491b8b00bcd1f1932))
* scope workspace sessions and member enrollment ([b6b7576](https://github.com/codasaurus-oss/codasaurus/commit/b6b7576410db6b077b3aed65f89b97ad28be5e00))
* separate instance operator authorization ([9fecbe0](https://github.com/codasaurus-oss/codasaurus/commit/9fecbe0a83888f21f61e25eee555a889a60f14a9))
* **setup:** create the GitHub App under an organization ([6f86343](https://github.com/codasaurus-oss/codasaurus/commit/6f863437ce0776c8e02a43e5b54191fb16c0622f))
* **setup:** dashboard-only GitHub App onboarding with auto-resolved install links ([f4c1796](https://github.com/codasaurus-oss/codasaurus/commit/f4c17964da2e6c50ec4d322b9c76e8e32dba5c9b))
* simplify settings and add MCP, RBAC and OAuth support ([#70](https://github.com/codasaurus-oss/codasaurus/issues/70)) ([0f1c34e](https://github.com/codasaurus-oss/codasaurus/commit/0f1c34e6985412fdf8a93a6770889568f87373aa))
* suppress baseline findings and add quality gates ([03e6c6a](https://github.com/codasaurus-oss/codasaurus/commit/03e6c6aee55bd267712c0cbd27ce8077611a5eb0))
* v1 hardening - multi-org tenant contract, idempotency and real-backend E2E ([48542f7](https://github.com/codasaurus-oss/codasaurus/commit/48542f75ddc522533453277271c5d8167eb643a0))


### Bug Fixes

* **api:** close remaining hardening gaps from full-repo audit ([e881e3f](https://github.com/codasaurus-oss/codasaurus/commit/e881e3f673ee4e70160af1cfa48f6ce3bd246b30))
* **auth:** non-secure cookies on plain http PUBLIC_URL ([ff6728e](https://github.com/codasaurus-oss/codasaurus/commit/ff6728e6bc4a28efa976607c176979b80c6735ee))
* **auth:** select a crypto provider for jsonwebtoken 10 ([b63db12](https://github.com/codasaurus-oss/codasaurus/commit/b63db123098b7448a0bc52f588c283f63423e7f7))
* bind OIDC accounts to verified provider identities ([af1149f](https://github.com/codasaurus-oss/codasaurus/commit/af1149fa2cc6e15b4f51360e755a5aac0534eece))
* bind queued reviews to stable repository identities ([89231fc](https://github.com/codasaurus-oss/codasaurus/commit/89231fca4012dc47a776bc0c4b60a675fa2c4776))
* **bot:** gate pre-merge checks on repo LLM toggle ([4fc2bb4](https://github.com/codasaurus-oss/codasaurus/commit/4fc2bb49e7a0600c8e341dd527111231b8111e4d))
* **bot:** read Jira/Linear credentials from DB config, not just env ([6826965](https://github.com/codasaurus-oss/codasaurus/commit/682696583fbb4f8ea5c9db6b767b9900088302e4))
* **ci:** refresh locked dependencies for the audit gate ([#31](https://github.com/codasaurus-oss/codasaurus/issues/31)) ([c3a91a1](https://github.com/codasaurus-oss/codasaurus/commit/c3a91a1091789e786e8d39b5211a3ae2f38b7880))
* **cli:** call env_set through the library crate ([8b3cdeb](https://github.com/codasaurus-oss/codasaurus/commit/8b3cdeb41ee59198d52bb4ba21c2ef272f0da5be))
* **cli:** ignore an empty GITHUB_APP_ID ([39c2099](https://github.com/codasaurus-oss/codasaurus/commit/39c209991a78677a3caf4993c1bb06a5de3d4f8e))
* configure the built-in ZITADEL login for local Compose ([ae8251a](https://github.com/codasaurus-oss/codasaurus/commit/ae8251abf1595ef90bb8cb92ac1db671f7cbb3a2))
* **dashboard:** hide learned rules from non-maintainers ([f43d575](https://github.com/codasaurus-oss/codasaurus/commit/f43d575494cefa811ed36aed1ec2584c092729e9))
* **dashboard:** remove decorative surface glow behind page heading ([61e1cff](https://github.com/codasaurus-oss/codasaurus/commit/61e1cff80987e360bdccf5141145a2c2d7cb4dbf))
* **db:** make v11 timestamp conversion work on fresh installs ([bcab557](https://github.com/codasaurus-oss/codasaurus/commit/bcab557169b9ff20261ef238769ff4f972ec2688))
* **db:** propagate errors instead of swallowing them in transactions ([7e797b4](https://github.com/codasaurus-oss/codasaurus/commit/7e797b446f124a45f82fa0f44844d9c28f354944))
* **db:** scope findings per review, add learning telemetry, fix fresh installs ([1286f04](https://github.com/codasaurus-oss/codasaurus/commit/1286f045995aca6a334f51b0345d49ba1e28a46e))
* dead-letter expired final review attempts ([2b549be](https://github.com/codasaurus-oss/codasaurus/commit/2b549be879e8cce075f02b9c4f6a0ee50d67878c))
* **deps:** use patched RSA and drop resolved audit ignores ([#68](https://github.com/codasaurus-oss/codasaurus/issues/68)) ([92b7e09](https://github.com/codasaurus-oss/codasaurus/commit/92b7e09ef90fa55fd9c40e0d4c07fe8dc607ae32))
* **detectors:** catch bare AKIA keys and ghu/ghr/xox-variant tokens ([697aef9](https://github.com/codasaurus-oss/codasaurus/commit/697aef9e349311e876dd4caeeb157b1a56747bea))
* enforce review queue identity and commit freshness ([0a1b152](https://github.com/codasaurus-oss/codasaurus/commit/0a1b152e77b1b3474b4cd103424343f9bc33e847))
* harden the review loop after an end-to-end run ([1ad7b02](https://github.com/codasaurus-oss/codasaurus/commit/1ad7b02ad4b3fb082b4e859ca600f5832988187b))
* **index:** edge deletion, method qualification, and scope tracking ([6338d01](https://github.com/codasaurus-oss/codasaurus/commit/6338d012175b8a89f49813db5b54c2cc3477e869))
* **learning:** deterministic rule precedence and scoped matching ([7ada465](https://github.com/codasaurus-oss/codasaurus/commit/7ada465a99e51981fd0f94d6d2bf8eb8f5a8e7bb))
* **learning:** scope dismissed_findings by repo to stop cross-repo collisions ([931bdaf](https://github.com/codasaurus-oss/codasaurus/commit/931bdaf34a9cf1e8e644a41f6697840666cfb585))
* **lint:** satisfy clippy on existing code ([e424bc3](https://github.com/codasaurus-oss/codasaurus/commit/e424bc3ac9975a47729444990eab34d44bc30ff2))
* **llm:** keep the cheap model free when the primary is free ([#37](https://github.com/codasaurus-oss/codasaurus/issues/37)) ([a15d666](https://github.com/codasaurus-oss/codasaurus/commit/a15d66626be8c038b53ae2d7afd3064234a55420))
* **llm:** only ever post the fenced code block from generate-tests ([eb9ae20](https://github.com/codasaurus-oss/codasaurus/commit/eb9ae20b6b615e84f091488b01bf2c6ab109e65d))
* make release builds independent of Swagger downloads ([c21e08b](https://github.com/codasaurus-oss/codasaurus/commit/c21e08b629a6cf7e44afd7ae72685a7913d9f55d))
* make timestamp upgrade idempotent ([edf5eb8](https://github.com/codasaurus-oss/codasaurus/commit/edf5eb86b66d7cbf7e8a449975a919c9a6aac6c2))
* **mcp:** default-deny write-looking tools, re-validate at call time ([3edbf72](https://github.com/codasaurus-oss/codasaurus/commit/3edbf72d7a0f26b3a09f9a32bd88c0f37abc0458))
* paginate GitHub installations during repository sync ([b91e9d2](https://github.com/codasaurus-oss/codasaurus/commit/b91e9d27d5b29046b2671d0e39a598aa4ed42fbf))
* preserve GitHub repository identity across sync ([3d1569f](https://github.com/codasaurus-oss/codasaurus/commit/3d1569f930f169eb27aafb77c74f0d18b9e8fefe))
* preserve independent repository settings updates ([c74854d](https://github.com/codasaurus-oss/codasaurus/commit/c74854da3127ada38f9d169779f75e80eebd77cf))
* protect repository discovery and detach ownership ([0a46211](https://github.com/codasaurus-oss/codasaurus/commit/0a46211c6f5c58270acb353a8b9f73532b6c694a))
* recheck pull request head before publishing reviews ([d26cc87](https://github.com/codasaurus-oss/codasaurus/commit/d26cc87608bbf1a63fe49f083e833e294439c9d9))
* reconcile GitHub review checks before publishing ([1a20fe9](https://github.com/codasaurus-oss/codasaurus/commit/1a20fe9beb868adbcfaba531426d5da48aa1c092))
* recover reviews blocked by active commit claims ([3a74b33](https://github.com/codasaurus-oss/codasaurus/commit/3a74b331e59f82eebf78614a9b9a5ace9ee2f115))
* redact GitHub check annotations ([b011d76](https://github.com/codasaurus-oss/codasaurus/commit/b011d765a1eddb4bff93978c53ef3bf5b19aebd7))
* redact model rationales in review findings ([02c2d79](https://github.com/codasaurus-oss/codasaurus/commit/02c2d7934a8ee1d1b2c850fb8ba9fcb6316c3c25))
* remove invalid migration marker ([b552667](https://github.com/codasaurus-oss/codasaurus/commit/b552667b47e118febb3d2e6932688e4a72e1a69a))
* report partial GitHub setup accurately ([6b6e548](https://github.com/codasaurus-oss/codasaurus/commit/6b6e54819280b965f21935085012dfb3aa0179e2))
* restore access after incomplete bootstrap ([14203bf](https://github.com/codasaurus-oss/codasaurus/commit/14203bf45978aef0d16befbfc7a50371a4ac5071))
* restore historical baseline schema ([7020acb](https://github.com/codasaurus-oss/codasaurus/commit/7020acb2d4bf0fde6725e6077814f9e55e10bdc7))
* restrict Docker builds to release inputs ([9a13629](https://github.com/codasaurus-oss/codasaurus/commit/9a136292bec93b89a2da29010c5e48c3ab668a6c))
* resume GitHub checks from saved reviews ([4913848](https://github.com/codasaurus-oss/codasaurus/commit/4913848dd380dfabc72779f0ba9204c4a1789bdc))
* retry incomplete dependency vulnerability scans ([ca753b6](https://github.com/codasaurus-oss/codasaurus/commit/ca753b6b621b9497d490383f31c04ed9e7b5660a))
* **review:** dedup auto-approve, fix severity model, add LLM fallback ([a768b38](https://github.com/codasaurus-oss/codasaurus/commit/a768b38b67039e05255757d6114993e1c744d3c9))
* revoke sessions when membership is removed ([a192e41](https://github.com/codasaurus-oss/codasaurus/commit/a192e410ee6a3fc2abe300c36e103e9560820c02))
* scope review state and installation lifecycle to organizations ([93eec29](https://github.com/codasaurus-oss/codasaurus/commit/93eec297ea62d7afb2d37f613809f9a6d3509ba1))
* **setup:** grant issues write for labels and PR comments ([2134d9a](https://github.com/codasaurus-oss/codasaurus/commit/2134d9abf4a93fa546b3fd697b9f86cf0b2dc585))
* **setup:** let the manifest page run its submit script ([ac36053](https://github.com/codasaurus-oss/codasaurus/commit/ac3605377b5e904f2da24a91dd19e95c583b391d))
* **setup:** only send manifest permissions GitHub accepts ([61cdaf9](https://github.com/codasaurus-oss/codasaurus/commit/61cdaf9b317883a67ee7a6d30509791e7281f44c))
* **setup:** treat empty env vars as unset ([8d19344](https://github.com/codasaurus-oss/codasaurus/commit/8d193443d279bd48137967d75d988317e1e1100f))
* **setup:** unblock the GitHub callback exchange page ([5f695ab](https://github.com/codasaurus-oss/codasaurus/commit/5f695ab8bb01294514cfa49bb205b34375006b3e))
* **setup:** validate Host header before using it in the app manifest ([f5a8227](https://github.com/codasaurus-oss/codasaurus/commit/f5a82277bed68ae390225193c9a8b0811453ffb0))
* **ui:** neutral background glows and small-screen responsiveness ([dbe0fb3](https://github.com/codasaurus-oss/codasaurus/commit/dbe0fb33af91433758d54c3a8d463f43e3d36c86))


### Performance Improvements

* **baseline:** batch diff-line and baseline queries (kill N+1) ([4ed34b0](https://github.com/codasaurus-oss/codasaurus/commit/4ed34b08bbb4ec1171ec6e23de21ec7e327497de))
* **db:** index repo_symbols name lookups ([5898ef7](https://github.com/codasaurus-oss/codasaurus/commit/5898ef78c9cfdf26ec245bd09802f15b8ac517d6))
* **index:** bulk UNNEST writes and single-query semantic grounding ([957ffee](https://github.com/codasaurus-oss/codasaurus/commit/957ffeeb9be596c7794d6e4afa4bb576106314f4))
