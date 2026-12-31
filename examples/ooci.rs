//! Build an image in an OCI image layout, publish one from a layout to a
//! store, pull one into a layout, sign one that is in a store, or verify
//! one.
//!
//! ```sh
//! cargo run --example ooci -- build ./layout app-arm64 --platform linux/arm64 --dir ./root --entrypoint /usr/bin/app
//! cargo run --example ooci -- build ./layout app-amd64 --platform linux/amd64 --base base --dir ./root --cmd serve --env MODE=production
//! cargo run --example ooci -- index ./layout app app-arm64 app-amd64
//! cargo run --example ooci -- save ./layout app-arm64 app.tar
//! cargo run --example ooci -- save ./layout app app.tar --platform linux/arm64
//! cargo run --features s3 --example ooci -- add-platform ./layout app-arm64 s3://bucket acme.com/tools/app:1.0
//! cargo run --features s3 --example ooci -- publish ./layout latest s3://bucket acme.com/tools/app:1.0
//! cargo run --features https --example ooci -- pull https://registry.example acme.com/tools/app:1.0 ./layout
//! cargo run --features s3 --example ooci -- sign s3://bucket acme.com/tools/app:1.0 images.key.pem chain.pem
//! cargo run --features https --example ooci -- verify https://registry.example acme.com/tools/app:1.0 root.cert.pem
//! ```
//!
//! To build, each `--dir` is a directory whose contents are a layer, owned
//! by root, in the order they are given. `--entrypoint`, `--cmd` and `--env`
//! may each be given more than once, and each adds a word or a variable.
//! `--base` is the name of an image in the same layout.
//!
//! To save, `--platform` is for `docker load` of an index: Docker's own
//! loader takes one image for one platform, and this says which.
//!
//! To sign, the key is an opki signer's, of ECDSA P-256, and the chain is
//! its certificate, its issuer's and the root's, one after another in one
//! file. To verify, the certificates are the roots of the image's
//! publisher: the image is verified against them with no lookup, as a tool
//! that knows nothing of opki would verify it.

use ooci::{
    Entry, History, ImageBuilder, ImageConfig, LayerOptions, Layout, Local, Platform, Platforms,
    Reference, Registry, SaveOptions, Signer, Trust,
};
use std::path::Path;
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
        ["build", layout, name, flags @ ..] => {
            let layout = Layout::create(*layout)?;
            let (mut platform, mut base, mut dirs) = (None, None, Vec::new());
            let mut config = ImageConfig::default();
            let mut flags = flags.iter();
            while let Some(flag) = flags.next() {
                let value = *flags.next().ok_or(format!("{flag} wants a value"))?;
                let word = |words: &mut Option<Vec<String>>| {
                    words.get_or_insert_with(Vec::new).push(value.to_string());
                };
                match *flag {
                    "--platform" => platform = Some(value.parse::<Platform>()?),
                    "--base" => base = Some(value),
                    "--dir" => dirs.push(value),
                    "--entrypoint" => word(&mut config.entrypoint),
                    "--cmd" => word(&mut config.cmd),
                    "--env" => config.env.push(value.to_string()),
                    other => return Err(format!("{other} is no flag of build").into()),
                }
            }
            let platform = platform.ok_or("build wants --platform OS/ARCH")?;
            let mut builder = ImageBuilder::new(platform).config(config);
            if let Some(base) = base {
                let found = layout.find(base)?;
                let found = found.ok_or(format!("the layout has no image {base:?}"))?;
                builder = builder.base(&found.digest);
            }
            for dir in dirs {
                // what the disk says of who owns a file is not asked: root
                let entries = Entry::from_directory(Path::new(dir), 0, 0)?;
                let layer = layout.add_layer(entries, &LayerOptions::default())?;
                println!(
                    "layer {} of {dir}: {}",
                    layer.diff_id, layer.descriptor.digest
                );
                builder = builder.layer_with(layer, History::by(format!("ooci build --dir {dir}")));
            }
            let image = builder.build(&layout)?;
            layout.set_ref(name, &image)?;
            println!("built {name}: {}", image.digest);
        }
        ["index", layout, name, manifests @ ..] if !manifests.is_empty() => {
            let layout = Layout::open(*layout)?;
            let mut images = Vec::new();
            for manifest in manifests {
                let found = layout.find(manifest)?;
                images.push(found.ok_or(format!("the layout has no image {manifest:?}"))?);
            }
            let index = layout.add_index(&images)?;
            layout.set_ref(name, &index)?;
            println!(
                "{name} is an index of {} platforms: {}",
                images.len(),
                index.digest
            );
        }
        ["add-platform", layout, named, store, reference] => {
            let reference: Reference = reference.parse()?;
            let registry = Registry::open(store)?;
            let layout = Layout::open(*layout)?;
            let index = registry.add_platform(&layout, Local::Named(named), &reference)?;
            println!("{reference} is now {}", index.digest);
        }
        ["save", layout, named, file, platform @ ..] => {
            // of an index, the platform that Docker's own loader is to load
            let mut options = SaveOptions::default();
            match platform {
                [] => {}
                ["--platform", platform] => options.docker = Some(platform.parse()?),
                _ => return Err("save takes --platform OS/ARCH and nothing else".into()),
            }
            let layout = Layout::open(*layout)?;
            let mut to = std::io::BufWriter::new(std::fs::File::create(file)?);
            layout.save_with(Some(Local::Named(named)), &options, &mut to)?;
            std::io::Write::flush(&mut to)?;
            println!("saved {named} to {file}");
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
                "usage: ooci build LAYOUT NAME --platform OS/ARCH [--base NAME] --dir DIR... \
                 [--entrypoint WORD]... [--cmd WORD]... [--env K=V]...\n       \
                 ooci index LAYOUT NAME MANIFEST-NAME... | \
                 ooci save LAYOUT NAME FILE.tar [--platform OS/ARCH]\n       \
                 ooci add-platform LAYOUT NAME STORE REFERENCE\n       \
                 ooci publish LAYOUT NAME STORE REFERENCE | ooci pull STORE REFERENCE LAYOUT\n       \
                 ooci sign STORE REFERENCE KEY.pem CHAIN.pem | ooci verify STORE REFERENCE ROOT.pem..."
            );
            std::process::exit(2);
        }
    }
    Ok(())
}
