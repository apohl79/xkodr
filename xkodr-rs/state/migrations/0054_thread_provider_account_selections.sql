CREATE TABLE thread_provider_account_selections (
    thread_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    account_kind TEXT NOT NULL,
    PRIMARY KEY(thread_id, provider_id)
);
