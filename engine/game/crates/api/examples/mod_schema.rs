//! Prints `mod.toml`'s JSON Schema ([`api::manifest::schema::text`]), for the copy the website serves at
//! [`api::manifest::schema::URL`]: `cargo run -q -p api --example mod_schema > website/public/schemas/mod.schema.json`.
//! The test `the_website_serves_this_schema` (manifest/schema/tests.rs) fails when that copy is not this one.

fn main() {
    print!("{}", api::manifest::schema::text());
}
