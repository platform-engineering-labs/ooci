//! Publish an image from an OCI image layout to a store, or pull one into a
//! layout.
//!
//! ```sh
//! cargo run --features s3 --example ooci -- publish ./layout latest s3://bucket acme.com/tools/app:1.0
//! cargo run --features https --example ooci -- pull https://registry.example acme.com/tools/app:1.0 ./layout
//! ```

use ooci::{Layout, Local, Platforms, Reference, Registry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["publish", layout, named, store, reference] => {
            let reference: Reference = reference.parse()?;
            let registry = Registry::open(store)?;
            let published =
                registry.publish(&Layout::open(*layout)?, Local::Named(named), &reference)?;
            println!("published {reference} as {}", published.digest);
        }
        ["pull", store, reference, layout] => {
            let reference: Reference = reference.parse()?;
            let registry = Registry::open_source(store)?;
            let pulled = registry.pull(&reference, &Platforms::All, &Layout::create(*layout)?)?;
            println!("pulled {reference}: {}", pulled.digest);
        }
        _ => {
            eprintln!(
                "usage: ooci publish LAYOUT NAME STORE REFERENCE | ooci pull STORE REFERENCE LAYOUT"
            );
            std::process::exit(2);
        }
    }
    Ok(())
}
