-- Separate from voice signalling. Only the accounts Worker has access.
CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY NOT NULL,
    email_key TEXT NOT NULL UNIQUE,
    created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS challenges (
    id TEXT PRIMARY KEY NOT NULL,
    email_key TEXT NOT NULL,
    proof TEXT NOT NULL,
    created INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    claim TEXT
);
CREATE INDEX IF NOT EXISTS by_mail ON challenges(email_key,created);
CREATE INDEX IF NOT EXISTS by_creation ON challenges(created);
CREATE TABLE IF NOT EXISTS sessions (
    digest TEXT PRIMARY KEY NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS by_account ON sessions(account_id);
CREATE INDEX IF NOT EXISTS by_expiry ON sessions(expires);

CREATE TABLE IF NOT EXISTS profiles (
 account TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
 name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS book (
 owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
 target TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
 contact INTEGER DEFAULT 0, blocked INTEGER DEFAULT 0,
 PRIMARY KEY(owner,target), CHECK(owner<>target)
);
CREATE TABLE IF NOT EXISTS encounters (
 device TEXT NOT NULL REFERENCES sessions(digest) ON DELETE CASCADE,
 mine TEXT NOT NULL UNIQUE, other TEXT NOT NULL, slot INTEGER NOT NULL,
 until INTEGER NOT NULL, PRIMARY KEY(device,slot)
);
CREATE INDEX IF NOT EXISTS meeting_expiry ON encounters(until);
CREATE TABLE IF NOT EXISTS invites (
 id TEXT PRIMARY KEY, sender TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
 device TEXT NOT NULL REFERENCES sessions(digest) ON DELETE CASCADE,
 recipient TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
 room TEXT NOT NULL, sealed TEXT NOT NULL, created INTEGER NOT NULL, until INTEGER NOT NULL,
 UNIQUE(sender,recipient)
);
CREATE INDEX IF NOT EXISTS inbox ON invites(recipient,until);
CREATE INDEX IF NOT EXISTS sent_invites ON invites(device);
CREATE TABLE IF NOT EXISTS push_devices (
 device TEXT PRIMARY KEY REFERENCES sessions(digest) ON DELETE CASCADE,
 registration TEXT UNIQUE NOT NULL
);
