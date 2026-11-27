pub fn database_url() -> String {
    let test_url = std::env::var("CODASAURUS_TEST_DATABASE_URL")
        .expect("CODASAURUS_TEST_DATABASE_URL must point to a dedicated disposable test database");

    if std::env::var("DATABASE_URL")
        .ok()
        .is_some_and(|runtime_url| same_database_target(&runtime_url, &test_url))
    {
        panic!(
            "CODASAURUS_TEST_DATABASE_URL must not equal DATABASE_URL; use a dedicated test database"
        );
    }

    test_url
}

fn same_database_target(left: &str, right: &str) -> bool {
    let Ok(left) = url::Url::parse(left) else {
        return false;
    };
    let Ok(right) = url::Url::parse(right) else {
        return false;
    };

    left.host_str() == right.host_str()
        && left.port().unwrap_or(5432) == right.port().unwrap_or(5432)
        && left.path() == right.path()
}
