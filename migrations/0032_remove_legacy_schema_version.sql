-- SQLx is the sole migration ledger now. The old application-managed ledger
-- has no runtime consumers and retaining it would leave redundant metadata.
DROP TABLE IF EXISTS schema_version;
