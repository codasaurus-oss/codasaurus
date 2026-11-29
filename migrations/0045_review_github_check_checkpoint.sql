-- A saved review can finish GitHub publication independently of analysis.
CREATE TABLE review_github_checks (
    review_id BIGINT PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    payload JSONB NOT NULL CHECK (jsonb_typeof(payload) = 'object')
);
