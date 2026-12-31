//! An image made from layers, and an index made from images.
//!
//! An image is the same bytes for the same layers, the same configuration
//! and the same times: nothing of the machine or of the day gets in unless
//! the caller puts it there.

use crate::{Body, Descriptor, Digest, Error, Layer, Layout, Platform, Result, media_type};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The media type of the configuration of an image.
pub const CONFIG_MEDIA_TYPE: &str = "application/vnd.oci.image.config.v1+json";

/// How an image is run, where whoever runs it says nothing else: what the
/// `config` of an OCI image configuration has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImageConfig {
    /// The user, and the group after a `:` where one is said, as a name or
    /// a number: `nobody`, `1000:1000`.
    pub user: Option<String>,
    /// The ports that are listened on: `8080/tcp`.
    pub exposed_ports: BTreeSet<String>,
    /// The environment, each as `NAME=value`.
    pub env: Vec<String>,
    /// What is run.
    pub entrypoint: Option<Vec<String>>,
    /// What is given to what is run, where nothing else is.
    pub cmd: Option<Vec<String>>,
    /// The paths that are volumes.
    pub volumes: BTreeSet<String>,
    /// The directory it is run in.
    pub working_dir: Option<String>,
    pub labels: BTreeMap<String, String>,
    /// The signal that stops it: `SIGTERM`.
    pub stop_signal: Option<String>,
}

/// One step of how an image came to be, as its configuration tells it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct History {
    /// What made the step.
    pub created_by: Option<String>,
    pub comment: Option<String>,
    pub author: Option<String>,
}

impl History {
    /// A step that `created_by` made.
    pub fn by(created_by: impl Into<String>) -> History {
        History {
            created_by: Some(created_by.into()),
            ..History::default()
        }
    }
}

/// A step of how an image is made: a layer, or nothing but what is told
/// of it.
struct Step {
    layer: Option<Layer>,
    told: History,
}

/// Makes an image for one platform: a configuration and a manifest, of
/// layers that are in a layout.
///
/// ```
/// # fn main() -> ooci::Result<()> {
/// # let dir = tempfile::tempdir()?;
/// use ooci::{Entry, ImageBuilder, ImageConfig, Layout, LayerOptions, Platform};
///
/// let layout = Layout::create(dir.path().join("layout"))?;
/// let hello = b"#!/bin/sh\necho hello\n";
/// let entries = vec![Entry::file("usr/bin/hello", 0o755, hello.len() as u64, &hello[..])];
/// let layer = layout.add_layer(entries, &LayerOptions::default())?;
///
/// let mut config = ImageConfig::default();
/// config.entrypoint = Some(vec!["/usr/bin/hello".to_string()]);
/// let image = ImageBuilder::new(Platform::new("linux", "arm64"))
///     .layer(layer)
///     .config(config)
///     .build(&layout)?;
/// layout.set_ref("hello", &image)?;
/// # Ok(())
/// # }
/// ```
pub struct ImageBuilder {
    platform: Platform,
    base: Option<Digest>,
    steps: Vec<Step>,
    config: ImageConfig,
    created: u64,
}

/// A manifest, as it is written.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Written<'a> {
    schema_version: u32,
    media_type: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    config: Option<&'a Descriptor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    layers: Option<&'a [Descriptor]>,
}

/// Write `value` as JSON with no space in it, and the names of every
/// object in the order of their bytes: whatever order they were put in, and
/// however the library that holds them keeps them.
pub(crate) fn canonical(value: &Value, to: &mut String) -> serde_json::Result<()> {
    match value {
        Value::Array(items) => {
            to.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    to.push(',');
                }
                canonical(item, to)?;
            }
            to.push(']');
        }
        Value::Object(fields) => {
            let mut names: Vec<&String> = fields.keys().collect();
            names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            to.push('{');
            for (at, name) in names.into_iter().enumerate() {
                if at > 0 {
                    to.push(',');
                }
                to.push_str(&serde_json::to_string(name)?);
                to.push(':');
                canonical(&fields[name], to)?;
            }
            to.push('}');
        }
        scalar => to.push_str(&serde_json::to_string(scalar)?),
    }
    Ok(())
}

/// A time as a configuration has it: RFC 3339, in UTC, to the second.
fn written(seconds: u64) -> Result<String> {
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
        .and_then(|at| at.format(&Rfc3339).ok())
        .ok_or_else(|| {
            let why = "the time it is made at cannot be written";
            Error::InvalidConfig("the configuration".to_string(), why.to_string())
        })
}

/// The platform that the configuration `config` says the image is for.
/// `what` is what an error says the configuration is.
pub(crate) fn platform_of(what: &str, config: &[u8]) -> Result<Platform> {
    let bad = |why: &str| Error::InvalidConfig(what.to_string(), why.to_string());
    let config: Value = serde_json::from_slice(config).map_err(|error| bad(&error.to_string()))?;
    let text = |name: &str| config[name].as_str().filter(|text| !text.is_empty());
    let os = text("os").ok_or_else(|| bad("it does not say its os"))?;
    let architecture =
        text("architecture").ok_or_else(|| bad("it does not say its architecture"))?;
    let mut platform = Platform::new(os, architecture);
    platform.variant = text("variant").map(str::to_string);
    platform.os_version = text("os.version").map(str::to_string);
    Ok(platform)
}

impl ImageBuilder {
    /// An image for `platform`, with no layers, made at the Unix epoch. The
    /// platform is taken in its normal form, [`Platform::normalized`], and
    /// is written so.
    pub fn new(platform: Platform) -> ImageBuilder {
        ImageBuilder {
            // as it is written in its normal form
            platform: platform.normalized(),
            base: None,
            steps: Vec::new(),
            config: ImageConfig::default(),
            created: 0,
        }
    }

    /// On the image whose manifest is `manifest` in the layout it is built
    /// in: its layers and its history come first, and its configuration is
    /// what this one begins from. An index is taken for its manifest of the
    /// platform that is built.
    pub fn base(mut self, manifest: &Digest) -> ImageBuilder {
        self.base = Some(manifest.clone());
        self
    }

    /// With `layer` on top of the layers it has.
    pub fn layer(self, layer: Layer) -> ImageBuilder {
        self.layer_with(layer, History::default())
    }

    /// With `layer` on top, and what its history says of it.
    pub fn layer_with(mut self, layer: Layer, history: History) -> ImageBuilder {
        let (layer, told) = (Some(layer), history);
        self.steps.push(Step { layer, told });
        self
    }

    /// With a step in its history that made no layer.
    pub fn history(mut self, history: History) -> ImageBuilder {
        let (layer, told) = (None, history);
        self.steps.push(Step { layer, told });
        self
    }

    /// Run as `config` says.
    pub fn config(mut self, config: ImageConfig) -> ImageBuilder {
        self.config = config;
        self
    }

    /// Made `seconds` after the Unix epoch. It is the epoch itself where
    /// nothing is said, so that an image is the same bytes whenever it is
    /// made.
    pub fn created(mut self, seconds: u64) -> ImageBuilder {
        self.created = seconds;
        self
    }

    /// Write the image's configuration and its manifest to `layout`, and
    /// give what names the manifest, with its platform.
    ///
    /// The same layers, the same configuration and the same times are the
    /// same bytes, and so the same digest.
    ///
    /// On a base image, what is run is the base's unless it is said here.
    /// The environment is the base's with each variable that is said here
    /// in place of the one of its name, or after the others. Labels, ports
    /// and volumes are the base's and these. An entrypoint that is said
    /// here with no cmd takes the base's cmd away, which was for the
    /// base's entrypoint.
    ///
    /// # Errors
    ///
    /// - [`Error::MissingContent`] where the layout lacks a layer.
    /// - For a base: [`Error::NotFound`] where the layout has no such
    ///   manifest, [`Error::NoMatchingPlatform`] where it is an index with
    ///   no manifest for the platform, [`Error::WrongPlatform`] where it is
    ///   an image for another, and [`Error::InvalidConfig`] where its
    ///   configuration is not one.
    pub fn build(self, layout: &Layout) -> Result<Descriptor> {
        let within = || layout.root().display().to_string();
        let (mut config, mut layers) = match &self.base {
            Some(base) => self.based_on(layout, base)?,
            None => (Map::new(), Vec::new()),
        };
        let created = written(self.created)?;
        config.insert("os".into(), self.platform.os.clone().into());
        config.insert(
            "architecture".into(),
            self.platform.architecture.clone().into(),
        );
        if let Some(variant) = &self.platform.variant {
            config.insert("variant".into(), variant.clone().into());
        }
        if let Some(version) = &self.platform.os_version {
            config.insert("os.version".into(), version.clone().into());
        }
        config.insert("created".into(), created.clone().into());

        // how it is run
        let mut run = match config.remove("config") {
            Some(Value::Object(run)) => run,
            _ => Map::new(),
        };
        let said = &self.config;
        let mut set = |name: &str, value: Option<Value>| {
            if let Some(value) = value {
                run.insert(name.to_string(), value);
            }
        };
        set("User", said.user.clone().map(Value::from));
        set("WorkingDir", said.working_dir.clone().map(Value::from));
        set("StopSignal", said.stop_signal.clone().map(Value::from));
        set("Entrypoint", said.entrypoint.clone().map(Value::from));
        set("Cmd", said.cmd.clone().map(Value::from));
        if said.entrypoint.is_some() && said.cmd.is_none() {
            run.remove("Cmd");
        }
        if !said.env.is_empty() {
            let name = |variable: &str| variable.split('=').next().unwrap_or_default().to_string();
            let mut env: Vec<String> = match run.get("Env") {
                Some(Value::Array(env)) => env
                    .iter()
                    .filter_map(|variable| variable.as_str().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            for variable in &said.env {
                match env.iter_mut().find(|has| name(has) == name(variable)) {
                    Some(has) => *has = variable.clone(),
                    None => env.push(variable.clone()),
                }
            }
            run.insert("Env".to_string(), env.into());
        }
        let mut merge = |name: &str, more: Vec<(String, Value)>| {
            if more.is_empty() {
                return;
            }
            let mut all = match run.remove(name) {
                Some(Value::Object(all)) => all,
                _ => Map::new(),
            };
            all.extend(more);
            run.insert(name.to_string(), Value::Object(all));
        };
        let empty = |names: &BTreeSet<String>| -> Vec<(String, Value)> {
            names.iter().map(|name| (name.clone(), json!({}))).collect()
        };
        merge("ExposedPorts", empty(&said.exposed_ports));
        merge("Volumes", empty(&said.volumes));
        let labels = said.labels.iter();
        merge(
            "Labels",
            labels
                .map(|(name, value)| (name.clone(), value.clone().into()))
                .collect(),
        );
        if !run.is_empty() {
            config.insert("config".into(), Value::Object(run));
        }

        // the layers, and what is told of how it came to be
        let mut diff_ids = match config.get("rootfs").map(|rootfs| &rootfs["diff_ids"]) {
            Some(Value::Array(diff_ids)) => diff_ids.clone(),
            _ => Vec::new(),
        };
        let mut history = match config.remove("history") {
            Some(Value::Array(history)) => history,
            _ => Vec::new(),
        };
        for step in &self.steps {
            let (told, layer) = (&step.told, step.layer.as_ref());
            let mut entry = Map::new();
            entry.insert("created".into(), created.clone().into());
            for (name, text) in [
                ("created_by", &told.created_by),
                ("comment", &told.comment),
                ("author", &told.author),
            ] {
                if let Some(text) = text {
                    entry.insert(name.into(), text.clone().into());
                }
            }
            match layer {
                Some(layer) => {
                    let blob = &layer.descriptor;
                    if layout.size(&blob.digest)? != Some(blob.size) {
                        return Err(Error::MissingContent(blob.digest.to_string(), within()));
                    }
                    diff_ids.push(layer.diff_id.to_string().into());
                    layers.push(blob.clone());
                }
                None => {
                    entry.insert("empty_layer".into(), true.into());
                }
            }
            history.push(Value::Object(entry));
        }
        config.insert(
            "rootfs".into(),
            json!({"type": "layers", "diff_ids": diff_ids}),
        );
        if !history.is_empty() {
            config.insert("history".into(), history.into());
        }

        // written with its names in the order of their bytes, and no space
        let invalid = |error: serde_json::Error| {
            Error::InvalidConfig("the configuration".to_string(), error.to_string())
        };
        let mut text = String::new();
        canonical(&Value::Object(config), &mut text).map_err(invalid)?;
        let config = text.into_bytes();
        let digest = Digest::of(&config);
        layout.add_blob(&digest, &mut &config[..])?;
        let config = Descriptor::new(CONFIG_MEDIA_TYPE, digest, config.len() as u64);
        let manifest = Written {
            schema_version: 2,
            media_type: media_type::OCI_MANIFEST,
            config: Some(&config),
            layers: Some(&layers),
        };
        let manifest = serde_json::to_vec(&manifest).map_err(invalid)?;
        let mut descriptor = layout.add_manifest(&manifest)?;
        descriptor.platform = Some(self.platform);
        Ok(descriptor)
    }

    /// The configuration and the layers of the base image `base`, once it
    /// is seen to be for the platform that is built.
    fn based_on(
        &self,
        layout: &Layout,
        base: &Digest,
    ) -> Result<(Map<String, Value>, Vec<Descriptor>)> {
        let mut document = layout.document(base)?;
        if let Body::Index(index) = document.body() {
            let wanted = |entry: &&Descriptor| {
                let has = entry.platform.as_ref();
                has.is_some_and(|has| self.platform.matches(has))
            };
            let entry = index
                .manifests
                .iter()
                .find(wanted)
                .ok_or_else(|| Error::NoMatchingPlatform(format!("the index {base}")))?;
            document = layout.document(&entry.digest)?;
        }
        let what = format!("the configuration of {}", document.digest());
        let bad = |why: &str| Error::InvalidConfig(what.clone(), why.to_string());
        let manifest = document
            .as_manifest()
            .ok_or_else(|| bad("an index inside an index is no base"))?;
        let bytes = layout.small_blob(&manifest.config)?;
        let found = platform_of(&what, &bytes)?;
        if !self.platform.matches(&found) {
            return Err(Error::WrongPlatform {
                wanted: self.platform.to_string(),
                found: found.to_string(),
            });
        }
        let config: Value =
            serde_json::from_slice(&bytes).map_err(|error| bad(&error.to_string()))?;
        let Value::Object(config) = config else {
            return Err(bad("it is not a JSON object"));
        };
        let diff_ids = config
            .get("rootfs")
            .and_then(|rootfs| rootfs["diff_ids"].as_array());
        if diff_ids.map(Vec::len) != Some(manifest.layers.len()) {
            return Err(bad(
                "it does not have a diff_id for each layer of its manifest",
            ));
        }
        Ok((config, manifest.layers.clone()))
    }
}

impl Layout {
    /// The platform of the image whose manifest is `manifest`, as its
    /// configuration says it.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidManifest`] where `manifest` is an index, and
    /// [`Error::InvalidConfig`] where the configuration does not say.
    pub fn platform_of(&self, manifest: &Digest) -> Result<Platform> {
        let document = self.document(manifest)?;
        let image = document.as_manifest().ok_or_else(|| {
            let why = "it is an index, and has no platform of its own";
            Error::InvalidManifest(manifest.to_string(), why.to_string())
        })?;
        let what = format!("the configuration of {manifest}");
        platform_of(&what, &self.small_blob(&image.config)?)
    }

    /// Make an index of `manifests`, which are images in the layout, each
    /// for its own platform, and add it. Gives what names the index.
    ///
    /// Each is listed with its platform: the one its descriptor says, or
    /// the one its configuration says where its descriptor says none. They
    /// are listed in the order of their platforms, whatever order they are
    /// given in, and the index is written in one way: so the same manifests
    /// are the same index, with the same digest, as the one a tag becomes
    /// when they are added to it one at a time with
    /// [`Registry::add_platform`](crate::Registry::add_platform). An index
    /// in another order is added as its bytes, with
    /// [`Layout::add_manifest`].
    ///
    /// # Errors
    ///
    /// [`Error::MissingContent`] where the layout lacks one of them,
    /// [`Error::InvalidManifest`] for one that is itself an index, and
    /// [`Error::DuplicatePlatform`] for two of one platform.
    pub fn add_index(&self, manifests: &[Descriptor]) -> Result<Descriptor> {
        let mut entries: Vec<Descriptor> = Vec::new();
        for manifest in manifests {
            let document = match self.document(&manifest.digest) {
                Err(Error::NotFound(path)) => {
                    return Err(Error::MissingContent(
                        path,
                        self.root().display().to_string(),
                    ));
                }
                found => found?,
            };
            // in its normal form, so that one platform is written one way
            let platform = match &manifest.platform {
                Some(platform) if document.as_manifest().is_some() => platform.normalized(),
                _ => self.platform_of(&manifest.digest)?.normalized(),
            };
            if entries
                .iter()
                .any(|has| has.platform.as_ref().is_some_and(|has| has.same(&platform)))
            {
                return Err(Error::DuplicatePlatform(platform.to_string()));
            }
            let mut entry = document.descriptor().clone();
            entry.platform = Some(platform);
            entries.push(entry);
        }
        let invalid = |error: serde_json::Error| {
            Error::InvalidManifest("the index".to_string(), error.to_string())
        };
        let mut listed = Vec::new();
        for entry in &entries {
            listed.push(serde_json::to_value(entry).map_err(invalid)?);
        }
        let index = index_of(json!({ "schemaVersion": 2 }), listed).map_err(invalid)?;
        self.add_manifest(&index)
    }
}

/// The bytes of the index `index` with `entries` as its manifests: an OCI
/// image index whose entries are in the order of their platforms, written
/// with no space and the names of every object in the order of their bytes.
///
/// This is the one way an index is written here, whether it is made in one
/// go or a platform at a time: so that the same manifests are the same
/// index, with one digest, however it came to be.
pub(crate) fn index_of(mut index: Value, mut entries: Vec<Value>) -> serde_json::Result<Vec<u8>> {
    let order = |entry: &Value| {
        let platform = &entry["platform"];
        let text = |name: &str| platform[name].as_str().unwrap_or_default().to_string();
        let said = platform.is_object();
        (
            !said,
            text("os"),
            text("architecture"),
            text("variant"),
            text("os.version"),
        )
    };
    entries.sort_by_key(order);
    index["mediaType"] = media_type::OCI_INDEX.into();
    index["manifests"] = entries.into();
    let mut text = String::new();
    canonical(&index, &mut text)?;
    Ok(text.into_bytes())
}
