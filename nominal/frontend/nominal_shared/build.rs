#[path = "src/shared_unit_table.rs"]
mod shared_unit_table;

fn main() {
    shared_unit_table::write(std::path::Path::new("../../.."));
}
