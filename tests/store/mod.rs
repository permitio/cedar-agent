use std::error::Error;

mod files_tests;
mod links_tests;
mod parsing_tests;
mod snapshot_tests;
mod store_tests;
mod utils;
mod validation_tests;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;
