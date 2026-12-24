use std::path::Path;

use cedar_agent::files::read_json;
use cedar_agent::schemas::data::Entities;

use crate::store::TestResult;

#[tokio::test]
async fn an_unreadable_file_is_named_in_the_error() -> TestResult {
    for path in [
        "examples/missing.json",
        "README.md",
        "missing",
        "examples/schema.json",
    ] {
        let result = read_json::<Entities>(Path::new(path)).await;
        let error = result.err().ok_or("Expected the file to be rejected")?;
        assert!(error.to_string().contains(path));
    }
    Ok(())
}
