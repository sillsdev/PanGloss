//! Prints the contract JSON Schema; `rust/tools/gen-service-types.sh` is the caller.
#![allow(clippy::print_stdout)]

fn main() {
    print!("{}", pg_service::schema::service_schema_text());
}
