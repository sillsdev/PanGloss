//! Prints the contract JSON Schema, or with `cost-table` the cost table's; `rust/tools/gen-service-types.sh` is the caller.
#![allow(clippy::print_stdout)]

fn main() {
    if std::env::args().nth(1).as_deref() == Some("cost-table") {
        print!("{}", pg_service::schema::cost_table_schema_text());
    } else {
        print!("{}", pg_service::schema::service_schema_text());
    }
}
