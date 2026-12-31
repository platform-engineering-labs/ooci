//! Publish an image from an OCI image layout to a store, pull one into a
//! layout, sign one that is in a store, or verify one.
//!
//! ```sh
//! cargo run --features s3 --example ooci -- publish ./layout latest s3://bucket acme.com/tools/app:1.0
//! cargo run --features https --example ooci -- pull https://registry.example acme.com/tools/app:1.0 ./layout
//! cargo run --features s3 --example ooci -- sign s3://bucket acme.com/tools/app:1.0 images.key.pem chain.pem
//! cargo run --features https --example ooci -- verify https://registry.example acme.com/tools/app:1.0 root.cert.pem
//! ```
//!
//! To sign, the key is an opki signer's, of ECDSA P-256, and the chain is
//! its certificate, its issuer's and the root's, one after another in one
//! file. To verify, the certificates are the roots of the image's
//! publisher: the image is verified against them with no lookup, as a tool
//! that knows nothing of opki would verify it.

use ooci::{Layout, Local, Platforms, Reference, Registry, Signer, Trust};
use time::OffsetDateTime;

fn main() {
    // an error is said as it is written for a person
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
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
        ["sign", store, reference, key, chain] => {
            let reference: Reference = reference.parse()?;
            let signer = Signer::from_pem(
                &std::fs::read_to_string(key)?,
                &std::fs::read_to_string(chain)?,
            )?;
            let registry = Registry::open(store)?;
            let signature = registry.sign(&reference, &signer, OffsetDateTime::now_utc())?;
            println!("signed {reference}: the signature is {}", signature.digest);
        }
        ["verify", store, reference, roots @ ..] if !roots.is_empty() => {
            let reference: Reference = reference.parse()?;
            let now = OffsetDateTime::now_utc();
            let mut certificates = Vec::new();
            for file in roots {
                certificates.extend(ooci::certificates(&std::fs::read_to_string(file)?)?);
            }
            // who may sign an image is its publisher: the first part of its
            // name
            let publisher = reference.name().publisher().parse()?;
            let trust = Trust::roots(ooci::snapshot(&publisher, certificates, now));
            let verified = Registry::open_source(store)?.verify(&reference, &trust, now)?;
            for signature in &verified.signatures {
                let by = &signature.by;
                println!(
                    "signed by {:?} of {} (key {}) at {}",
                    by.name(),
                    by.publisher,
                    by.key_id(),
                    by.signed_at
                );
            }
            for refused in &verified.rejected {
                println!("not counted: {}: {}", refused.digest, refused.error);
            }
            // what was verified is a digest: a tag may name another later
            println!("verified {}", verified.reference());
        }
        _ => {
            eprintln!(
                "usage: ooci publish LAYOUT NAME STORE REFERENCE | ooci pull STORE REFERENCE LAYOUT\n       \
                 ooci sign STORE REFERENCE KEY.pem CHAIN.pem | ooci verify STORE REFERENCE ROOT.pem..."
            );
            std::process::exit(2);
        }
    }
    Ok(())
}
