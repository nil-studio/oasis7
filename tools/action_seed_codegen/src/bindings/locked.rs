//! Source closure of the proc/expression macros the decoder actually trusts.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PackageId {
    name: String,
    version: String,
    source: String,
}

fn package_id(entry: &toml::Value) -> Result<PackageId, String> {
    Ok(PackageId {
        name: entry
            .get("name")
            .and_then(|value| value.as_str())
            .ok_or("package name")?
            .into(),
        version: entry
            .get("version")
            .and_then(|value| value.as_str())
            .ok_or("package version")?
            .into(),
        source: entry
            .get("source")
            .and_then(|value| value.as_str())
            .ok_or("unqualified local macro source")?
            .into(),
    })
}

impl Graph {
    pub(super) fn pin_macro_sources(&self, owner: &str, package: &str) -> Result<(), String> {
        if !["serde", "serde_derive", "serde_json", "schemars"].contains(&package) {
            return Ok(());
        }
        let cache_key = (owner.to_owned(), package.to_owned());
        if self.pinned_macro_sources.borrow().contains(&cache_key) {
            return Ok(());
        }
        let version = self
            .owner_versions
            .get(owner)
            .ok_or("missing source owner version")?;
        let owners = self
            .locked_by_name
            .get(owner)
            .into_iter()
            .flatten()
            .map(|&index| &self.locked[index])
            .filter(|entry| {
                entry.get("version").and_then(|value| value.as_str()) == Some(version)
                    && entry.get("source").is_none()
            })
            .collect::<Vec<_>>();
        let [source] = owners.as_slice() else {
            return Err(format!(
                "missing or ambiguous locked source owner {owner} {version}"
            ));
        };
        let mut found = false;
        let mut seen = BTreeSet::new();
        for selector in source
            .get("dependencies")
            .and_then(|value| value.as_array())
            .ok_or("owner dependency IDs")?
        {
            let selector = selector.as_str().ok_or("owner dependency selector")?;
            if selector.split_whitespace().next() != Some(package) {
                continue;
            }
            let target = self.select_locked(selector)?;
            let id = package_id(target)?;
            self.macro_source_record(
                format!("binding.macro_use.{owner}.{id:?}"),
                format!("{owner} {version} path=crates/{owner} -> {id:?}"),
            );
            self.visit_locked(target, &mut seen)?;
            found = true;
        }
        if !found {
            return Err(format!(
                "owner lacks locked macro dependency {owner} -> {package}"
            ));
        }
        self.pinned_macro_sources.borrow_mut().insert(cache_key);
        Ok(())
    }

    fn select_locked(&self, spec: &str) -> Result<&toml::Value, String> {
        let parts = spec.split_whitespace().collect::<Vec<_>>();
        if parts.is_empty() || parts.len() > 3 {
            return Err(format!("unclosed locked dependency ID {spec}"));
        }
        let source = if parts.len() == 3 {
            Some(
                parts[2]
                    .strip_prefix("(")
                    .and_then(|value| value.strip_suffix(")"))
                    .ok_or("locked dependency source ID")?,
            )
        } else {
            None
        };
        let matches = self
            .locked_by_name
            .get(parts[0])
            .into_iter()
            .flatten()
            .map(|&index| &self.locked[index])
            .filter(|candidate| {
                (parts.len() == 1
                    || candidate.get("version").and_then(|value| value.as_str()) == Some(parts[1]))
                    && source.is_none_or(|source| {
                        candidate.get("source").and_then(|value| value.as_str()) == Some(source)
                    })
            })
            .collect::<Vec<_>>();
        let [target] = matches.as_slice() else {
            return Err(format!("missing or ambiguous locked dependency ID {spec}"));
        };
        Ok(target)
    }

    fn visit_locked(
        &self,
        entry: &toml::Value,
        seen: &mut BTreeSet<PackageId>,
    ) -> Result<(), String> {
        let id = PackageId {
            name: entry
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("locked package name")?
                .into(),
            version: entry
                .get("version")
                .and_then(|v| v.as_str())
                .ok_or("locked package version")?
                .into(),
            source: entry
                .get("source")
                .and_then(|v| v.as_str())
                .ok_or("unqualified local macro source")?
                .into(),
        };
        if !seen.insert(id.clone()) {
            return Ok(());
        }
        let checksum = entry
            .get("checksum")
            .and_then(|v| v.as_str())
            .ok_or("macro source checksum")?;
        if !id.source.starts_with("registry+")
            || checksum.len() != 64
            || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!("unqualified macro source: {id:?}"));
        }
        self.macro_source_record(
            format!("binding.macro_source.{id:?}"),
            format!("{id:?} checksum={checksum}"),
        );
        self.pin_package_overrides(&id)?;
        if let Some(dependencies) = entry.get("dependencies") {
            for dependency in dependencies.as_array().ok_or("locked dependency array")? {
                let spec = dependency.as_str().ok_or("locked dependency selector")?;
                let target = self.select_locked(spec)?;
                let target_id = PackageId {
                    name: target
                        .get("name")
                        .and_then(|v| v.as_str())
                        .ok_or("dependency name")?
                        .into(),
                    version: target
                        .get("version")
                        .and_then(|v| v.as_str())
                        .ok_or("dependency version")?
                        .into(),
                    source: target
                        .get("source")
                        .and_then(|v| v.as_str())
                        .ok_or("unqualified local macro dependency")?
                        .into(),
                };
                self.macro_source_record(
                    format!("binding.macro_dependency.{id:?}.{target_id:?}"),
                    format!("{id:?} -> {target_id:?}"),
                );
                self.visit_locked(target, seen)?;
            }
        }
        Ok(())
    }

    fn pin_package_overrides(&self, id: &PackageId) -> Result<(), String> {
        if let Some(patches) = self.workspace.get("patch") {
            for (source, table) in patches.as_table().ok_or("workspace patch table")? {
                let matches = source == "crates-io"
                    && id.source == "registry+https://github.com/rust-lang/crates.io-index"
                    || id.source.strip_prefix("registry+") == Some(source.as_str());
                if !matches {
                    continue;
                }
                for (alias, spec) in table.as_table().ok_or("patch source table")? {
                    if spec
                        .get("package")
                        .and_then(|v| v.as_str())
                        .unwrap_or(alias)
                        == id.name
                    {
                        self.macro_source_record(
                            format!("binding.macro_patch.{source}.{alias}"),
                            format!("{source} {alias} {spec}"),
                        );
                    }
                }
            }
        }
        if let Some(replacements) = self.workspace.get("replace") {
            for (selector, spec) in replacements
                .as_table()
                .ok_or("workspace replacement table")?
            {
                let (prefix, version) = selector
                    .rsplit_once(':')
                    .ok_or("unclosed replacement package ID")?;
                let name = prefix.rsplit('#').next().unwrap();
                if name == id.name && version == id.version {
                    self.macro_source_record(
                        format!("binding.macro_replace.{selector}"),
                        format!("{selector} {spec}"),
                    );
                }
            }
        }
        Ok(())
    }
}
