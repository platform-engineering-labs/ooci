//! An image verified against what its publisher has in DNS, read through a
//! zone that is held in memory.

#![cfg(feature = "dns")]

mod common;

use common::multi;
use common::signing::{Pki, SIGNED};
use ooci::opki::{
    self, Algorithm,
    dns::{self, Lookup, TxtAnswer, TxtRrset},
};
use ooci::ostore::MemoryStore;
use ooci::{Local, Reference, Registry, Trust};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use time::OffsetDateTime;

/// A validated zone held in memory. Names not in it are proven absent.
#[derive(Clone, Default)]
struct Zone {
    sets: Arc<Mutex<BTreeMap<String, TxtRrset>>>,
}

impl Zone {
    fn publish(&self, sets: Vec<TxtRrset>) {
        let mut held = self.sets.lock().unwrap();
        for set in sets {
            held.insert(set.name.clone(), set);
        }
    }

    fn remove(&self, name: &str) {
        self.sets.lock().unwrap().remove(name);
    }
}

impl Lookup for Zone {
    fn txt<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = opki::Result<TxtAnswer>> + Send + 'a>> {
        Box::pin(async move {
            Ok(match self.sets.lock().unwrap().get(name) {
                Some(set) => TxtAnswer::Records {
                    values: set.values.clone(),
                    ttl: set.ttl,
                },
                None => TxtAnswer::Absent { ttl: 60 },
            })
        })
    }
}

#[test]
fn an_image_is_verified_against_what_its_publisher_has_in_dns() {
    let (made, image, _) = multi();
    let registry = Registry::new(Box::new(Arc::new(MemoryStore::new())));
    let reference: Reference = "acme.com/tools/app:2.0".parse().unwrap();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    let pki = Pki::new("acme.com", Algorithm::EcdsaP256);
    registry.sign(&reference, &pki.signer(), SIGNED).unwrap();

    // the publisher's certificates, as it publishes them
    let zone = Zone::default();
    let mut certificates = pki.chain();
    certificates.reverse();
    zone.publish(dns::desired_records(&pki.domain, &certificates, 300, 3953).unwrap());
    let trust = Trust::lookup(zone.clone()).unwrap();
    // the clock is the machine's, as the lookup's is: the certificates
    // were valid when the image was signed, which is what is asked
    let now = OffsetDateTime::now_utc();
    let verified = registry.verify(&reference, &trust, now).unwrap();
    assert_eq!(verified.descriptor, image);
    assert_eq!(verified.signatures[0].by.name(), "images");
    assert_eq!(verified.signatures[0].by.publisher, pki.domain);

    // a signer whose certificate the publisher has withdrawn is no signer
    // of its any more
    zone.remove(&dns::cert_name(&pki.domain, &pki.signer.key_id()));
    let error = registry.verify(&reference, &trust, now).unwrap_err();
    assert_eq!(error.code(), "certificate-not-found");

    // and a publisher with nothing in DNS has no trust to hold a signature
    // to
    let nothing = Trust::lookup(Zone::default()).unwrap();
    let error = registry.verify(&reference, &nothing, now).unwrap_err();
    assert_eq!(error.code(), "no-opki-records");
}
