//! Exact locked sources supporting the existing tuple-string key constructor.
//! Read-only: no Cargo invocation, network, cache repair or replacement encoder.
use super::*;
const RESOLVE: &str = r#"
import hashlib, json, os, pathlib, sys, tarfile, tomllib
root=pathlib.Path(sys.argv[1]).resolve()
lock=tomllib.loads((root/'Cargo.lock').read_text())
home=pathlib.Path(os.environ['CARGO_HOME']).resolve() if 'CARGO_HOME' in os.environ else pathlib.Path.home()/'.cargo'
# Standard Cargo registry mapping only. Do not print environment/config values.
if any(k.startswith('CARGO_SOURCE_') and k.endswith('_REPLACE_WITH') for k in os.environ):
    raise RuntimeError('unsupported environment source replacement')
if 'CARGO_REGISTRIES_CRATES_IO_INDEX' in os.environ:
    raise RuntimeError('unsupported environment registry mapping')
configs={home/'config',home/'config.toml'}
for ancestor in [root,*root.parents]: configs.update([ancestor/'.cargo/config',ancestor/'.cargo/config.toml'])
for config in configs:
    if not config.is_file(): continue
    data=tomllib.loads(config.read_text())
    if data.get('paths'): raise RuntimeError('unsupported Cargo paths override')
    for name,source in data.get('source',{}).items():
        if 'replace-with' in source or name=='crates-io': raise RuntimeError('unsupported Cargo source mapping')
    if data.get('registries',{}).get('crates-io'): raise RuntimeError('unsupported Cargo registry mapping')
ignored={'.cargo-ok','.cargo-checksum.json'}
def manifest(files):
    return json.dumps([[path,len(body),hashlib.sha256(body).hexdigest()] for path,body in sorted(files.items())],ensure_ascii=True,separators=(',',':')).encode('ascii')
def actual_files(directory):
    files={}
    for path in directory.rglob('*'):
        if path.is_symlink(): raise RuntimeError('symlink in locked package source')
        if not path.is_file(): continue
        rel=path.relative_to(directory).as_posix()
        if rel not in ignored: files[rel]=path.read_bytes()
    return files
for name,selected in [('serde_json',['src/ser.rs']),('serde_core',['src/ser/impls.rs'])]:
    packages=[p for p in lock.get('package',[]) if p.get('name')==name]
    if len(packages)!=1: raise RuntimeError('ambiguous locked backend '+name)
    package=packages[0];version=package['version'];source=package.get('source');checksum=package.get('checksum','')
    if source!='registry+https://github.com/rust-lang/crates.io-index' or len(checksum)!=64 or any(c not in '0123456789abcdef' for c in checksum):
        raise RuntimeError('unsupported locked backend identity '+name)
    candidates=[]
    for directory in (home/'registry/src').glob('*/'+name+'-'+version):
        if directory.is_symlink() or not directory.is_dir(): raise RuntimeError('unsupported package source directory')
        cargo=tomllib.loads((directory/'Cargo.toml').read_text()).get('package',{})
        if cargo.get('name')!=name or cargo.get('version')!=version: raise RuntimeError('package source identity mismatch')
        files=actual_files(directory);serialized=manifest(files)
        candidates.append((serialized,files))
    if not candidates: raise RuntimeError('missing actual locked source '+name)
    if any(m!=candidates[0][0] for m,_ in candidates): raise RuntimeError('ambiguous different package source manifests')
    actual,files=candidates[0] # every candidate's complete manifest is identical
    prefix=name+'-'+version+'/'
    for archive in (home/'registry/cache').glob('*/'+name+'-'+version+'.crate'):
        if archive.is_symlink() or hashlib.sha256(archive.read_bytes()).hexdigest()!=checksum:
            raise RuntimeError('present archive does not authenticate locked package')
        archived={}
        with tarfile.open(archive,'r:gz') as contents:
            for member in contents.getmembers():
                if member.isdir(): continue
                if not member.isfile() or not member.name.startswith(prefix): raise RuntimeError('unsupported archive member')
                rel=member.name[len(prefix):];path=pathlib.PurePosixPath(rel)
                if path.is_absolute() or '..' in path.parts or rel in archived: raise RuntimeError('invalid archive path')
                if rel not in ignored: archived[rel]=contents.extractfile(member).read()
        if manifest(archived)!=actual: raise RuntimeError('actual source differs from authenticated archive')
    record=[name,version,source,checksum,'canonical-json-manifest-v1-sha256',hashlib.sha256(actual).hexdigest(),'file-count',str(len(files))]
    for path in selected:
        if path not in files: raise RuntimeError('missing key backend file')
        record += [path,hashlib.sha256(files[path]).hexdigest()]
    print(json.dumps(record))
"#;
fn python() -> Result<&'static str, String> {
    for executable in [
        "python3",
        "python3.14",
        "python3.13",
        "python3.12",
        "python3.11",
    ] {
        if std::process::Command::new(executable)
            .args([
                "-c",
                "import sys; sys.exit(0 if sys.version_info >= (3,11) else 1)",
            ])
            .output()
            .is_ok_and(|result| result.status.success())
        {
            return Ok(executable);
        }
    }
    Err("locked backend source qualification requires Python 3.11+ stdlib".into())
}
pub(super) fn qualify(root: &Path, model: &mut Model) -> Result<(), String> {
    let output = std::process::Command::new(python()?)
        .arg("-c")
        .arg(RESOLVE)
        .arg(root)
        .output()
        .map_err(|e| format!("locked key backend resolver: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "locked key backend source unavailable: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let lines = text.lines().collect::<Vec<_>>();
    if lines.len() != 2 {
        return Err("locked key backend resolver inventory".into());
    }
    for (line, name) in lines.into_iter().zip(["serde_json", "serde_core"]) {
        let record = serde_json::from_str::<Vec<String>>(line)
            .map_err(|e| format!("locked key backend resolver record: {e}"))?;
        if record.first().map(String::as_str) != Some(name) {
            return Err("locked key backend resolver identity".into());
        }
        let line = record.join("\t");
        model.semantics.insert(
            format!("key_backend.{name}"),
            format!("key-tuple-string-backend-v2;{line}"),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_source_manifest_is_stable_without_archive_and_rejects_ambiguity() {
        let directory = crate::test_temp_root().join(format!(
            "key-backend-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let create = r#"
import pathlib,tarfile,io,hashlib,sys
root=pathlib.Path(sys.argv[1]);home=root/'cargo';packages=[]
for name,version,file in [('serde_json','1.0.157','src/ser.rs'),('serde_core','1.0.229','src/ser/impls.rs')]:
    archive=home/'registry/cache/test-registry'/(name+'-'+version+'.crate');archive.parent.mkdir(parents=True,exist_ok=True)
    files={'Cargo.toml':('[package]\nname="'+name+'"\nversion="'+version+'"\n').encode(),file:b'// selected\n','src/transitive.rs':b'// transitive\n'}
    with tarfile.open(archive,'w:gz') as output:
        for path,body in files.items():
            member=tarfile.TarInfo(name+'-'+version+'/'+path);member.size=len(body);output.addfile(member,io.BytesIO(body))
            actual=home/'registry/src/test-registry'/(name+'-'+version)/path;actual.parent.mkdir(parents=True,exist_ok=True);actual.write_bytes(body)
    (root/(name+'.saved')).write_bytes(archive.read_bytes())
    checksum=hashlib.sha256(archive.read_bytes()).hexdigest()
    packages.append('[[package]]\nname="'+name+'"\nversion="'+version+'"\nsource="registry+https://github.com/rust-lang/crates.io-index"\nchecksum="'+checksum+'"\n')
(root/'Cargo.lock').write_text('version=4\n'+'\n'.join(packages))
"#;
        assert!(
            std::process::Command::new(python().unwrap())
                .arg("-c")
                .arg(create)
                .arg(&directory)
                .status()
                .unwrap()
                .success()
        );
        let run = || {
            std::process::Command::new(python().unwrap())
                .arg("-c")
                .arg(RESOLVE)
                .arg(&directory)
                .env("CARGO_HOME", directory.join("cargo"))
                .output()
                .unwrap()
        };
        let valid = run();
        assert!(
            valid.status.success(),
            "{}",
            String::from_utf8_lossy(&valid.stderr)
        );
        let cache = directory.join("cargo/registry/cache");
        std::fs::remove_dir_all(&cache).unwrap();
        let without = run();
        assert!(without.status.success());
        assert_eq!(without.stdout, valid.stdout);
        let transitive =
            directory.join("cargo/registry/src/test-registry/serde_json-1.0.157/src/transitive.rs");
        std::fs::write(&transitive, "// changed transitive").unwrap();
        let changed = run();
        assert!(changed.status.success());
        assert_ne!(
            changed.stdout, valid.stdout,
            "old pinned manifest cannot accept changed transitive input"
        );
        let archive = cache.join("test-registry/serde_json-1.0.157.crate");
        std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
        std::fs::copy(directory.join("serde_json.saved"), archive).unwrap();
        assert!(!run().status.success());
        std::fs::write(&transitive, "// transitive\n").unwrap();
        let extra = transitive.parent().unwrap().join("injected.rs");
        std::fs::write(&extra, "// injected").unwrap();
        assert!(!run().status.success());
        std::fs::remove_file(extra).unwrap();
        let duplicate = directory.join("cargo/registry/src/second-registry/serde_json-1.0.157");
        std::fs::create_dir_all(duplicate.join("src")).unwrap();
        let original = directory.join("cargo/registry/src/test-registry/serde_json-1.0.157");
        for file in ["Cargo.toml", "src/ser.rs", "src/transitive.rs"] {
            std::fs::copy(original.join(file), duplicate.join(file)).unwrap();
        }
        assert!(run().status.success());
        std::fs::write(
            duplicate.join("src/transitive.rs"),
            "// different duplicate",
        )
        .unwrap();
        assert!(!run().status.success());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
