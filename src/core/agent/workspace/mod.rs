//! Operator-only file management. The reply runtime has a separate, read-only
//! library interface restricted to granted excerpts and computed sales quotes.
mod formats;
pub(crate) mod library;
mod pricing;

use crate::core::brain_profiles::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

const DIR: &str = "workspace_folder";
const INVALID: &str = "workspace_format";
const LIMIT: &str = "workspace_limit";
const FIELDS: &str = "workspace_fields";
const STALE: &str = "workspace_changed";
const MAX: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Mount {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Mount {
    fn pin(path: &Path) -> Result<Self> {
        require(
            path.is_absolute() && fs::symlink_metadata(path)?.is_dir(),
            DIR,
        )?;
        // Keep the chooser's spelling (e.g. macOS /var vs /private/var).
        // Resolve aliases for containment checks, not for display or relative lookup.
        require(
            !path.components().any(|c| matches!(c, Component::ParentDir)),
            DIR,
        )?;
        let meta = path.metadata()?;
        Ok(Self {
            path: path.to_path_buf(),
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    fn open(&self) -> Result<LocalDir> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.path)?;
        let m = dir.metadata()?;
        require((m.dev(), m.ino()) == (self.device, self.inode), STALE)?;
        Ok(LocalDir(dir))
    }

    fn contains(&self, path: &Path) -> Result<bool> {
        for parent in path.canonicalize()?.ancestors() {
            let m = parent.metadata()?;
            if (m.dev(), m.ino()) == (self.device, self.inode) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn directory(&self, relative: &Path) -> Result<LocalDir> {
        let mut dir = self.open()?;
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(Error(DIR));
            };
            let name = name.to_str().ok_or(Error(DIR))?;
            require(visible(name), DIR)?;
            dir = LocalDir(dir.open_component(name, libc::O_RDONLY | libc::O_DIRECTORY)?);
            require(dir.0.metadata()?.dev() == self.device, DIR)?;
        }
        Ok(dir)
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>> {
        let mut dir = self.open()?;
        let mut parts = path
            .strip_prefix(&self.path)
            .map_err(|_| Error(DIR))?
            .components()
            .peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err(Error(DIR));
            };
            let name = name.to_str().ok_or(Error(DIR))?;
            require(visible(name), DIR)?;
            if parts.peek().is_some() {
                dir = LocalDir(dir.open_component(name, libc::O_RDONLY | libc::O_DIRECTORY)?);
                require(dir.0.metadata()?.dev() == self.device, DIR)?;
            } else {
                let file = dir.open_component(name, libc::O_RDONLY)?;
                let m = file.metadata()?;
                require(m.nlink() == 1 && m.dev() == self.device, DIR)?;
                require(m.len() <= MAX, LIMIT)?;
                let mut bytes = Vec::new();
                file.take(MAX + 1).read_to_end(&mut bytes)?;
                require(bytes.len() <= MAX as usize, LIMIT)?;
                return Ok(bytes);
            }
        }
        Err(Error(DIR))
    }
}

fn visible(name: &str) -> bool {
    !name.starts_with('.') && !name.starts_with("~$") && !name.chars().any(char::is_control)
}

fn source_type(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "csv"
            | "tsv"
            | "json"
            | "xml"
            | "pdf"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
            | "docx"
            | "xlsx"
            | "xls"
            | "ods"
    )
    .then_some(ext)
}

fn browse(dir: &LocalDir, device: u64) -> Result<Value> {
    let mut entries = Vec::new();
    for name in dir.names()? {
        if !visible(&name) {
            continue;
        }
        // Inspect entries without following links or opening special files.
        use std::os::fd::AsRawFd;
        let c = std::ffi::CString::new(name.as_str()).map_err(|_| Error(DIR))?;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: the directory FD and component live through fstatat. A successful
        // call initializes the stat buffer. Entries can disappear during a refresh.
        let meta = unsafe {
            if libc::fstatat(
                dir.0.as_raw_fd(),
                c.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            ) != 0
            {
                continue;
            }
            stat.assume_init()
        };
        if meta.st_dev as u64 != device {
            continue;
        }
        let folder = meta.st_mode & libc::S_IFMT == libc::S_IFDIR;
        if !folder
            && (meta.st_mode & libc::S_IFMT != libc::S_IFREG
                || meta.st_nlink != 1
                || source_type(&name).is_none())
        {
            continue;
        }
        entries.push(json!({"name":name, "folder":folder, "size":meta.st_size}));
        require(entries.len() <= 10000, LIMIT)?;
    }
    Ok(json!({"entries":entries}))
}

// These are reserved paths, not grants supplied by a turn or a file name.
// Do not touch Downloads until the operator actually uses the output folder.
#[derive(Serialize)]
struct Defaults {
    sources: PathBuf,
    templates: PathBuf,
    output: PathBuf,
}

impl Defaults {
    fn new(home: &Path, folder: &str) -> Result<Self> {
        require(
            home.is_absolute()
                && home.parent().is_some()
                && !folder.starts_with('.')
                && !folder.is_empty()
                && !folder.contains('/'),
            DIR,
        )?;
        let root = home.join("Wbot").join(folder);
        Ok(Self {
            sources: root.join("知识库"),
            templates: root.join("模板"),
            output: home.join("Downloads/Wbot").join(folder),
        })
    }

    // Check both existing ancestors (including aliases) and the intended path
    // before mkdir. A read-only parent must never receive even an empty folder.
    fn separate(path: &Path, other: &Mount) -> Result<()> {
        let existing = path.ancestors().find(|p| p.exists()).ok_or(Error(DIR))?;
        require(
            !other.contains(existing)? && !other.path.starts_with(path),
            "workspace_overlap",
        )?;
        if existing == path {
            require(
                !Mount::pin(path)?.contains(&other.path)?,
                "workspace_overlap",
            )?;
        }
        Ok(())
    }

    fn validate(&self, settings: &Settings) -> Result<()> {
        // Provisioning one default must not create a subtree in the other
        // read-only mount. Existing input folders may be shared explicitly.
        for (path, empty, others) in [
            (
                &self.sources,
                settings.sources.is_empty(),
                &settings.templates,
            ),
            (
                &self.templates,
                settings.templates.is_empty(),
                &settings.sources,
            ),
        ] {
            if empty && !path.exists() {
                for other in others {
                    Self::separate(path, other)?;
                }
            }
        }
        if let Some(out) = &settings.output {
            if settings.sources.is_empty() {
                Self::separate(&self.sources, out)?;
            }
            if settings.templates.is_empty() {
                Self::separate(&self.templates, out)?;
            }
        } else {
            for input in settings.sources.iter().chain(&settings.templates) {
                Self::separate(&self.output, input)?;
            }
        }
        Ok(())
    }

    fn prepare(&self, home: &Path, path: &Path, store: &Store) -> Result<Mount> {
        Self::separate(path, &Mount::pin(&store.root)?)?;
        let mut dir = Mount::pin(home)?.open()?;
        for part in path
            .strip_prefix(home)
            .map_err(|_| Error(DIR))?
            .components()
        {
            let name = part.as_os_str().to_str().ok_or(Error(DIR))?;
            dir = match dir.open_component(name, libc::O_RDONLY | libc::O_DIRECTORY) {
                Ok(child) => LocalDir(child),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => dir.child(name, true)?,
                Err(_) => return Err(Error(DIR)),
            };
        }
        let mount = Mount::pin(path)?;
        require(dir.same(&mount.open()?)?, STALE)?;
        Ok(mount)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    // Keep the first human-readable name across role renames. The suffix isolates
    // equal names and separate accounts. Older settings only contain overrides.
    #[serde(default)]
    folder: String,
    generation: u64,
    sources: Vec<Mount>,
    templates: Vec<Mount>,
    output: Option<Mount>,
    #[serde(default)]
    library: library::Policy,
}
impl Settings {
    fn load(store: &Store, key: &Path) -> Result<Self> {
        if !store.exists(key)? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&store.bytes(key, 65536)?)?)
    }
    fn view(&self, defaults: &Defaults) -> Value {
        json!({"generation":self.generation, "defaults":defaults,"retrieval":self.library.enabled,
               "sources":self.sources.iter().map(|m|&m.path).collect::<Vec<_>>(),
               "templates":self.templates.iter().map(|m|&m.path).collect::<Vec<_>>(),
               "output":self.output.as_ref().map(|m|&m.path)})
    }
    fn validate(&self, store: &Store) -> Result<()> {
        let state = Mount::pin(&store.root)?;
        for m in self
            .sources
            .iter()
            .chain(&self.templates)
            .chain(&self.output)
        {
            m.open()?;
            require(!m.contains(&state.path)? && !state.contains(&m.path)?, DIR)?;
        }
        if let Some(out) = &self.output {
            for m in self.sources.iter().chain(&self.templates) {
                require(
                    !m.contains(&out.path)? && !out.contains(&m.path)?,
                    "workspace_overlap",
                )?;
            }
        }
        Ok(())
    }
    fn update(&self, req: &Value) -> Result<Self> {
        let mounts = |name: &str, old: &[Mount]| -> Result<Vec<Mount>> {
            let paths: Vec<PathBuf> = serde_json::from_value(req[name].clone())?;
            require(paths.len() <= 16, LIMIT)?;
            paths
                .into_iter()
                .map(|p| match old.iter().find(|m| m.path == p) {
                    Some(m) => Ok(m.clone()),
                    None => Mount::pin(&p),
                })
                .collect()
        };
        let output: Option<PathBuf> = serde_json::from_value(req["output"].clone())?;
        Ok(Self {
            folder: self.folder.clone(),
            generation: self.generation + 1,
            library: if serde_json::from_value::<Vec<PathBuf>>(req["sources"].clone())?
                == self
                    .sources
                    .iter()
                    .map(|m| m.path.clone())
                    .collect::<Vec<_>>()
            {
                self.library.clone()
            } else {
                library::Policy::default()
            },
            sources: mounts("sources", &self.sources)?,
            templates: mounts("templates", &self.templates)?,
            output: match output {
                Some(p) if self.output.as_ref().is_some_and(|m| m.path == p) => self.output.clone(),
                Some(p) => Some(Mount::pin(&p)?),
                None => None,
            },
        })
    }
}

pub(crate) fn control(
    store: &Store,
    ctx: &AccountContext,
    req: &Value,
    home: &Path,
) -> Result<Value> {
    let field = |name: &str| req[name].as_str().ok_or(Error("invalid_arguments"));
    let role = field("role_id")?;
    let op = field("op")?;
    require(field("account_id")? == ctx.account_id(), "not_found")?;
    let scope = sha256(&canonical(&(ctx.account_id(), role))?);
    let key = PathBuf::from("agent-workspaces").join(format!("{scope}.json"));
    let check = || -> Result<Settings> {
        require(
            store
                .list(ctx)?
                .1
                .iter()
                .any(|r| r.role_id == role && !r.archived),
            "not_found",
        )?;
        let settings = Settings::load(store, &key)?;
        require(
            op == "get" || req["generation"].as_u64() == Some(settings.generation),
            STALE,
        )?;
        Ok(settings)
    };
    require(
        matches!(
            op,
            "get"
                | "save"
                | "folder"
                | "preview"
                | "inspect"
                | "fill"
                | "order"
                | "library"
                | "sync"
                | "browse"
                | "upload"
        ),
        "invalid_arguments",
    )?;
    let mut settings = check()?;
    if settings.folder.is_empty() {
        let _guard = store.lock()?;
        settings = check()?;
        if settings.folder.is_empty() {
            let entry = store
                .list(ctx)?
                .1
                .into_iter()
                .find(|r| r.role_id == role && !r.archived)
                .ok_or(Error("not_found"))?;
            let draft = store.role(
                ctx,
                &RoleRef {
                    role_id: entry.role_id,
                    revision_id: entry.draft_revision_id,
                },
            )?;
            let label: String = draft
                .name
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
                .take(28)
                .collect();
            let label = if label.trim().is_empty() {
                "智能体"
            } else {
                label.trim()
            };
            settings.folder = format!("{label}-{}", &scope[..10]);
            let bytes = serde_json::to_vec(&settings)?;
            require(bytes.len() <= 65536, LIMIT)?;
            store.persist(&key, &bytes, true)?;
        }
    }
    let defaults = Defaults::new(home, &settings.folder)?;
    match op {
        "get" => return Ok(settings.view(&defaults)),
        "library" => {
            library::configure(&mut settings, req, &defaults, home, store)?;
            settings.generation += 1;
            let bytes = serde_json::to_vec(&settings)?;
            require(bytes.len() <= 65536, LIMIT)?;
            let _guard = store.lock()?;
            check()?;
            store.persist(&key, &bytes, true)?;
            return Ok(settings.view(&defaults));
        }
        "sync" => return library::sync(store, &scope, &settings, req["force"] == true),
        "save" => {
            let next = settings.update(req)?;
            // A disconnected volume must not prevent revoking another mount.
            let only_revoking = next.sources.iter().all(|m| settings.sources.contains(m))
                && next
                    .templates
                    .iter()
                    .all(|m| settings.templates.contains(m))
                && (next.output.is_none() || next.output == settings.output);
            if !only_revoking {
                next.validate(store)?;
            }
            if !only_revoking
                || next
                    .sources
                    .iter()
                    .chain(&next.templates)
                    .chain(&next.output)
                    .all(|m| m.open().is_ok())
            {
                defaults.validate(&next)?;
            }
            let bytes = serde_json::to_vec(&next)?;
            require(bytes.len() <= 65536, LIMIT)?;
            let _guard = store.lock()?;
            check()?;
            store.persist(&key, &bytes, true)?;
            return Ok(next.view(&defaults));
        }
        _ => (),
    }
    settings.validate(store)?;
    defaults.validate(&settings)?;
    let group = match op {
        "folder" => field("group")?,
        "preview" | "browse" | "upload" => "sources",
        "inspect" | "fill" => "templates",
        _ => "output",
    };
    let selected = match group {
        "sources" | "templates" => {
            let (mounts, path) = if group == "sources" {
                (&mut settings.sources, &defaults.sources)
            } else {
                (&mut settings.templates, &defaults.templates)
            };
            if mounts.is_empty() {
                mounts.push(defaults.prepare(home, path, store)?);
            }
            let index = req.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            mounts.get(index).ok_or(Error(DIR))?.clone()
        }
        "output" => {
            if settings.output.is_none() {
                settings.output = Some(defaults.prepare(home, &defaults.output, store)?);
            }
            settings.output.clone().ok_or(Error(DIR))?
        }
        _ => return Err(Error("invalid_arguments")),
    };
    if op == "folder" {
        return Ok(json!({"path": selected.path}));
    }
    // Only the desktop operator can add a new file. The destination is resolved
    // from this role's pinned knowledge root, never from a supplied output path.
    if matches!(op, "browse" | "upload") {
        let root = selected;
        let relative = Path::new(field("relative")?);
        let dir = root.directory(relative)?;
        if op == "browse" {
            let mut result = browse(&dir, root.device)?;
            library::decorate(store, &scope, &settings, req, &mut result)?;
            return Ok(result);
        }
        let dest = root.path.join(relative);
        let source = Path::new(field("path")?);
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error(INVALID))?;
        require(visible(name), INVALID)?;
        let ext = source_type(name).ok_or(Error(INVALID))?;
        let state = Mount::pin(&store.root)?;
        require(!state.contains(source)?, DIR)?;
        let bytes = Mount::pin(source.parent().ok_or(Error(DIR))?)?.read(source)?;
        formats::preview(&bytes, &ext)?;
        let check_dest = || -> Result<()> {
            require(dir.same(&root.directory(relative)?)?, STALE)?;
            for template in &settings.templates {
                require(!template.contains(&dest)?, "workspace_overlap")?;
            }
            if settings.templates.is_empty() && defaults.templates.exists() {
                require(
                    !Mount::pin(&defaults.templates)?.contains(&dest)?,
                    "workspace_overlap",
                )?;
            }
            Ok(())
        };
        check_dest()?;
        publish(&dir, name, &bytes, || {
            let guard = store.lock()?;
            check()?;
            settings.validate(store)?;
            check_dest()?;
            Ok(guard)
        })?;
        return Ok(json!({"path":dest.join(name)}));
    }
    let (label, ext, bytes) = if op == "order" {
        let ext = field("format")?;
        (
            "订单",
            ext.to_string(),
            formats::order(field("table")?, ext)?,
        )
    } else {
        let path = Path::new(field("path")?);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or(Error(INVALID))?
            .to_ascii_lowercase();
        let mounts = if op == "preview" {
            &settings.sources
        } else {
            &settings.templates
        };
        let mount = mounts
            .iter()
            .find(|m| path.starts_with(&m.path))
            .ok_or(Error(DIR))?;
        let bytes = mount.read(path)?;
        if op == "preview" {
            return formats::preview(&bytes, &ext);
        }
        let digest = sha256(&bytes);
        if op == "inspect" {
            let fields = formats::fields(&bytes, &ext)?;
            return Ok(json!({"fields":fields,"digest":digest}));
        }
        require(field("digest")? == digest, STALE)?;
        (
            "PI",
            ext.clone(),
            formats::fill(&bytes, &ext, &req["values"])?,
        )
    };
    if settings.output.is_none() {
        settings.output = Some(defaults.prepare(home, &defaults.output, store)?);
    }
    let output = settings.output.as_ref().ok_or(Error(DIR))?;
    let dir = output.open()?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("{label}-{}.{}", &id[..12], ext);
    publish(&dir, &name, &bytes, || {
        let guard = store.lock()?;
        check()?;
        settings.validate(store)?;
        Ok(guard)
    })?;
    Ok(json!({"path":output.path.join(name)}))
}

fn publish(
    dir: &LocalDir,
    name: &str,
    bytes: &[u8],
    verify: impl FnOnce() -> Result<fs::File>,
) -> Result<()> {
    let temp = format!(".{}.tmp", uuid::Uuid::new_v4().simple());
    let mut file = dir.open(&temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        let _guard = verify()?;
        match dir.publish(&temp, name, false) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(Error("workspace_exists"))
            }
            other => Ok(other?),
        }
    })();
    let _ = dir.unlink(&temp);
    result
}
