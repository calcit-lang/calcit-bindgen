//! Generate deterministic typed Calcit Snapshot bindings from external WIT packages.
//!
//! Parses a `.wit` file or WIT package directory via `wit_parser::Resolve::push_path` and emits
//! a standalone Calcit Snapshot (`.cirru`) containing nominal `defstruct`, `defenum`, WIT
//! `resource` handles, and `defwasm-import` declarations matching Calcit's Component Canonical
//! ABI conventions.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use wit_parser::{
    Flags, Function, FunctionKind, Handle, InterfaceId, PackageId, Resolve, Type, TypeDef,
    TypeDefKind, TypeId, TypeOwner, WorldItem,
};

use crate::names::{insert_unique, kebab, pascal};

pub const IMPORT_WIT_OUTPUT_FILE: &str = "bindings.cirru";

/// Selection target within a parsed WIT package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportWitTarget {
    /// Import a single WIT interface by `<namespace>:<package>/<interface>[@<version>]`
    /// (or bare `<interface>` within the root package).
    Interface(String),
    /// Import all interfaces imported by the named WIT world in the root package.
    World(String),
}

/// Options for generating Calcit bindings from an external WIT package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportWitOptions {
    pub target: ImportWitTarget,
    pub namespace: String,
}

/// Result metadata returned after generating Calcit bindings from WIT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportWitResult {
    pub output_path: PathBuf,
    pub namespace: String,
    pub interfaces: Vec<String>,
    pub type_count: usize,
    pub import_count: usize,
}

/// Parse a `.wit` file or package directory and write `<out>/bindings.cirru`.
pub fn import_wit_to_directory(
    wit_path: impl AsRef<Path>,
    options: &ImportWitOptions,
    out_dir: impl AsRef<Path>,
) -> Result<ImportWitResult, String> {
    let rendered = render_calcit_from_wit_path(wit_path.as_ref(), options)?;
    let out_dir = out_dir.as_ref();
    fs::create_dir_all(out_dir).map_err(|error| {
        format!(
            "failed to create output directory {}: {error}",
            out_dir.display()
        )
    })?;
    let output_path = out_dir.join(IMPORT_WIT_OUTPUT_FILE);
    fs::write(&output_path, &rendered.source).map_err(|error| {
        format!(
            "failed to write generated Calcit bindings to {}: {error}",
            output_path.display()
        )
    })?;
    Ok(ImportWitResult {
        output_path,
        namespace: options.namespace.clone(),
        interfaces: rendered.interfaces,
        type_count: rendered.type_count,
        import_count: rendered.import_count,
    })
}

/// Rendered Calcit Snapshot source and summary counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedWitImport {
    pub source: String,
    pub interfaces: Vec<String>,
    pub type_count: usize,
    pub import_count: usize,
}

/// Parse a `.wit` file or WIT package directory and render a Calcit Snapshot string.
pub fn render_calcit_from_wit_path(
    wit_path: &Path,
    options: &ImportWitOptions,
) -> Result<RenderedWitImport, String> {
    let mut resolve = Resolve::default();
    let (root_package, _) = resolve
        .push_path(wit_path)
        .map_err(|error| format!("failed to parse WIT at {}: {error:#}", wit_path.display()))?;
    render_calcit_from_resolve(&resolve, root_package, options)
}

/// Parse an inline `.wit` document and render a Calcit Snapshot string.
pub fn render_calcit_from_wit_str(
    file_name: &str,
    wit_source: &str,
    options: &ImportWitOptions,
) -> Result<RenderedWitImport, String> {
    let mut resolve = Resolve::default();
    let root_package = resolve
        .push_str(file_name, wit_source)
        .map_err(|error| format!("failed to parse WIT {file_name}: {error:#}"))?;
    render_calcit_from_resolve(&resolve, root_package, options)
}

fn render_calcit_from_resolve(
    resolve: &Resolve,
    root_package: PackageId,
    options: &ImportWitOptions,
) -> Result<RenderedWitImport, String> {
    validate_calcit_namespace(&options.namespace)?;
    let selected_interfaces = select_interfaces(resolve, root_package, &options.target)?;
    if selected_interfaces.is_empty() {
        return Err("selected WIT target contains no importable interfaces".to_owned());
    }

    let mut collector = TypeCollector::new(resolve, &options.namespace);
    for &(iface_id, ref iface_key) in &selected_interfaces {
        let iface = &resolve.interfaces[iface_id];
        // Collect all explicitly declared nominal types in the selected interface first
        // (sorted deterministically by WIT type name).
        let mut type_names: Vec<(&String, &TypeId)> = iface.types.iter().collect();
        type_names.sort_by(|a, b| a.0.cmp(b.0));
        for (wit_name, &ty_id) in type_names {
            collector.collect_type(Type::Id(ty_id), &format!("{iface_key}.{wit_name}"), false)?;
        }

        // Collect all types referenced by imported functions (sorted deterministically by symbol).
        let mut func_entries: Vec<(&String, &Function)> = iface.functions.iter().collect();
        func_entries.sort_by(|a, b| a.0.cmp(b.0));
        for (symbol, func) in func_entries {
            let fn_path = format!("{iface_key}#{symbol}");
            for (idx, param) in func.params.iter().enumerate() {
                collector.collect_type(
                    param.ty,
                    &format!("{fn_path}.params[{idx}] ({})", param.name),
                    true,
                )?;
            }
            if let Some(result_ty) = func.result {
                collector.collect_type(result_ty, &format!("{fn_path}.result"), false)?;
            }
        }
    }

    let mut defs: BTreeMap<String, RenderedDef> = BTreeMap::new();
    let mut seen_defs: BTreeMap<String, String> = BTreeMap::new();

    // Register nominal types in `:defs`.
    let type_count = collector.nominal_defs.len();
    for (origin_id, calcit_name) in &collector.origin_to_name {
        let rendered = collector.render_nominal_def(*origin_id, calcit_name)?;
        let owner = format_type_origin(resolve, *origin_id);
        insert_unique(&mut seen_defs, calcit_name, &owner, "Calcit type")?;
        defs.insert(calcit_name.clone(), rendered);
    }

    // Register `defwasm-import` functions in `:defs`.
    let mut import_count = 0usize;
    for &(iface_id, ref iface_key) in &selected_interfaces {
        let iface = &resolve.interfaces[iface_id];
        let mut func_entries: Vec<(&String, &Function)> = iface.functions.iter().collect();
        func_entries.sort_by(|a, b| a.0.cmp(b.0));
        for (symbol, func) in func_entries {
            let def_name = derive_import_def_name(resolve, func)?;
            let owner = format!("{iface_key}#{symbol}");
            insert_unique(&mut seen_defs, &def_name, &owner, "Calcit import")
                .map_err(|error| {
                    format!(
                        "{error}; import each conflicting interface into its own namespace with --interface"
                    )
                })?;
            let rendered = collector.render_import_def(iface_key, symbol, func, &def_name)?;
            defs.insert(def_name, rendered);
            import_count += 1;
        }
    }

    // Add standard Snapshot entrypoints (`main!` / `reload!`).
    defs.insert(
        "main!".to_owned(),
        RenderedDef {
            doc: String::new(),
            code: "defn main! () 0".to_owned(),
            ffi: None,
            schema: "Fn (-> Number)".to_owned(),
        },
    );
    defs.insert(
        "reload!".to_owned(),
        RenderedDef {
            doc: String::new(),
            code: "defn reload! () 0".to_owned(),
            ffi: None,
            schema: "Fn (-> Number)".to_owned(),
        },
    );

    let interface_names: Vec<String> = selected_interfaces
        .iter()
        .map(|(_, key)| key.clone())
        .collect();
    let source = render_snapshot(&options.namespace, &interface_names, &defs);
    Ok(RenderedWitImport {
        source,
        interfaces: interface_names,
        type_count,
        import_count,
    })
}

fn select_interfaces(
    resolve: &Resolve,
    root_package: PackageId,
    target: &ImportWitTarget,
) -> Result<Vec<(InterfaceId, String)>, String> {
    match target {
        ImportWitTarget::Interface(requested) => {
            // 1. Exact canonical interface ID match across all packages in the resolve.
            let mut exact_matches = Vec::new();
            for (iface_id, _) in resolve.interfaces.iter() {
                if let Some(canonical) = resolve.id_of(iface_id)
                    && canonical == *requested
                {
                    exact_matches.push((iface_id, canonical));
                }
            }
            if exact_matches.len() == 1 {
                return Ok(exact_matches);
            }

            // 2. Bare interface name within the root package (e.g. `--interface store`).
            if let Some(&iface_id) = resolve.packages[root_package].interfaces.get(requested) {
                let canonical = resolve.id_of(iface_id).ok_or_else(|| {
                    format!("WIT interface `{requested}` has no canonical package id")
                })?;
                return Ok(vec![(iface_id, canonical)]);
            }

            let mut available = resolve
                .interfaces
                .iter()
                .filter_map(|(id, _)| resolve.id_of(id))
                .collect::<Vec<_>>();
            available.sort();
            Err(format!(
                "WIT interface `{requested}` not found; available interfaces: {}",
                if available.is_empty() {
                    "<none>".to_owned()
                } else {
                    available.join(", ")
                }
            ))
        }
        ImportWitTarget::World(world_name) => {
            let world_id = resolve
                .select_world(&[root_package], Some(world_name))
                .map_err(|error| format!("failed to select WIT world `{world_name}`: {error:#}"))?;
            let world = &resolve.worlds[world_id];
            let mut selected: BTreeMap<String, InterfaceId> = BTreeMap::new();
            for (key, item) in &world.imports {
                match item {
                    WorldItem::Interface { id, .. } => {
                        let canonical = resolve.id_of(*id).ok_or_else(|| {
                            format!(
                                "imported interface `{}` in world `{world_name}` has no canonical package id",
                                resolve.name_world_key(key)
                            )
                        })?;
                        selected.insert(canonical, *id);
                    }
                    WorldItem::Function(func) => {
                        return Err(format!(
                            "unsupported bare world-level function import `{}` in world `{world_name}`; Calcit `defwasm-import` requires an interface-scoped WIT import",
                            func.name
                        ));
                    }
                    WorldItem::Type { .. } => {}
                }
            }
            if selected.is_empty() {
                return Err(format!(
                    "WIT world `{world_name}` has no imported interfaces"
                ));
            }
            Ok(selected
                .into_iter()
                .map(|(canonical, id)| (id, canonical))
                .collect())
        }
    }
}

struct RenderedDef {
    doc: String,
    code: String,
    ffi: Option<String>,
    schema: String,
}

struct TypeCollector<'a> {
    resolve: &'a Resolve,
    namespace: &'a str,
    origin_to_name: BTreeMap<TypeId, String>,
    name_to_origin: BTreeMap<String, TypeId>,
    nominal_defs: BTreeSet<TypeId>,
    visiting: Vec<TypeId>,
}

impl<'a> TypeCollector<'a> {
    fn new(resolve: &'a Resolve, namespace: &'a str) -> Self {
        Self {
            resolve,
            namespace,
            origin_to_name: BTreeMap::new(),
            name_to_origin: BTreeMap::new(),
            nominal_defs: BTreeSet::new(),
            visiting: Vec::new(),
        }
    }

    fn collect_type(&mut self, ty: Type, path: &str, allow_borrow: bool) -> Result<(), String> {
        match ty {
            Type::Bool
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::S8
            | Type::S16
            | Type::S32
            | Type::S64
            | Type::F32
            | Type::F64
            | Type::Char
            | Type::String => Ok(()),
            Type::ErrorContext => Err(format!(
                "unsupported WIT type `error-context` at {path}; Calcit import-wit does not support error-context"
            )),
            Type::Id(id) => self.collect_type_id(id, path, allow_borrow),
        }
    }

    fn collect_type_id(
        &mut self,
        raw_id: TypeId,
        path: &str,
        allow_borrow: bool,
    ) -> Result<(), String> {
        let id = resolve_alias_chain(self.resolve, raw_id);
        if self.visiting.contains(&id) {
            let name = self.resolve.types[id]
                .name
                .as_deref()
                .unwrap_or("<anonymous>");
            return Err(format!(
                "recursive WIT type `{name}` at {path} is not supported by Calcit Canonical ABI"
            ));
        }

        let def = &self.resolve.types[id];
        match &def.kind {
            TypeDefKind::Record(record) => {
                if record.fields.is_empty() {
                    return Err(format!(
                        "WIT record at {path} must declare at least one field"
                    ));
                }
                if self.nominal_defs.contains(&id) {
                    return Ok(());
                }
                self.register_nominal(id, def, path)?;
                self.visiting.push(id);
                for field in &record.fields {
                    self.collect_type(field.ty, &format!("{path}.{}", field.name), false)?;
                }
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::Enum(enumeration) => {
                if enumeration.cases.is_empty() {
                    return Err(format!("WIT enum at {path} must declare at least one case"));
                }
                if self.nominal_defs.contains(&id) {
                    return Ok(());
                }
                self.register_nominal(id, def, path)?;
                Ok(())
            }
            TypeDefKind::Variant(variant) => {
                if variant.cases.is_empty() {
                    return Err(format!(
                        "WIT variant at {path} must declare at least one case"
                    ));
                }
                if self.nominal_defs.contains(&id) {
                    return Ok(());
                }
                self.register_nominal(id, def, path)?;
                self.visiting.push(id);
                for case in &variant.cases {
                    if let Some(payload) = case.ty {
                        self.collect_type(payload, &format!("{path}::{}", case.name), false)?;
                    }
                }
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::Resource => {
                if self.nominal_defs.contains(&id) {
                    return Ok(());
                }
                // Verify the resource has a canonical owning interface.
                let _ = resource_origin_interface(self.resolve, id, path)?;
                self.register_nominal(id, def, path)?;
                Ok(())
            }
            TypeDefKind::Handle(handle) => {
                let res_id = match handle {
                    Handle::Own(res_id) => *res_id,
                    Handle::Borrow(res_id) => {
                        if !allow_borrow {
                            return Err(format!(
                                "borrowed WIT resource handle at {path} is only allowed in parameter position"
                            ));
                        }
                        *res_id
                    }
                };
                self.collect_type_id(res_id, path, false)
            }
            TypeDefKind::Flags(flags) => {
                let _ = flags_calcit_type(flags, path)?;
                Ok(())
            }
            TypeDefKind::Tuple(tuple) => {
                if tuple.types.is_empty() {
                    return Err(format!(
                        "WIT tuple at {path} must have at least one element"
                    ));
                }
                self.visiting.push(id);
                for (index, item) in tuple.types.iter().enumerate() {
                    self.collect_type(*item, &format!("{path}.{index}"), false)?;
                }
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::Option(inner) => {
                self.visiting.push(id);
                self.collect_type(*inner, &format!("{path}.some"), false)?;
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::Result(result) => {
                self.visiting.push(id);
                if let Some(ok) = result.ok {
                    self.collect_type(ok, &format!("{path}.ok"), false)?;
                }
                if let Some(err) = result.err {
                    self.collect_type(err, &format!("{path}.err"), false)?;
                }
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::List(inner) => {
                if matches!(inner, Type::U8) {
                    return Ok(());
                }
                self.visiting.push(id);
                self.collect_type(*inner, &format!("{path}[]"), false)?;
                self.visiting.pop();
                Ok(())
            }
            TypeDefKind::Type(inner) => self.collect_type(*inner, path, allow_borrow),
            TypeDefKind::Stream(_) => Err(format!(
                "unsupported WIT type `stream` at {path}; Calcit import-wit does not yet support general WIT streams"
            )),
            TypeDefKind::Future(_) => Err(format!(
                "unsupported WIT type `future` at {path}; Calcit import-wit does not yet support WIT futures"
            )),
            TypeDefKind::FixedLengthList(_, _) => Err(format!(
                "unsupported WIT type `fixed-length-list` at {path}"
            )),
            TypeDefKind::Map(_, _) => Err(format!("unsupported WIT type `map` at {path}")),
            TypeDefKind::Unknown => Err(format!("unresolved WIT type at {path}")),
        }
    }

    fn register_nominal(&mut self, id: TypeId, def: &TypeDef, path: &str) -> Result<(), String> {
        let raw_name = def.name.as_deref().ok_or_else(|| {
            format!(
                "anonymous WIT {} at {path} is not supported; declare a named type",
                def.kind.as_str()
            )
        })?;
        let calcit_name = pascal(raw_name)?;
        if let Some(&existing_id) = self.name_to_origin.get(&calcit_name)
            && existing_id != id
        {
            return Err(format!(
                "generated Calcit type identifier {calcit_name:?} collides between {} and {}; import each conflicting interface into its own namespace with --interface",
                format_type_origin(self.resolve, existing_id),
                format_type_origin(self.resolve, id)
            ));
        }
        self.origin_to_name.insert(id, calcit_name.clone());
        self.name_to_origin.insert(calcit_name, id);
        self.nominal_defs.insert(id);
        Ok(())
    }

    fn render_type_expr(
        &self,
        ty: Type,
        qualify_local: bool,
        path: &str,
    ) -> Result<String, String> {
        match ty {
            Type::Bool => Ok("Bool".to_owned()),
            Type::U8 => Ok("UInt8".to_owned()),
            Type::U16 => Ok("UInt16".to_owned()),
            Type::U32 => Ok("UInt32".to_owned()),
            Type::U64 => Ok("UInt64".to_owned()),
            Type::S8 => Ok("Int8".to_owned()),
            Type::S16 => Ok("Int16".to_owned()),
            Type::S32 => Ok("Int32".to_owned()),
            Type::S64 => Ok("Int64".to_owned()),
            Type::F32 => Ok("Float32".to_owned()),
            Type::F64 => Ok("Float64".to_owned()),
            Type::Char => Ok("Char".to_owned()),
            Type::String => Ok("String".to_owned()),
            Type::ErrorContext => Err(format!("unsupported WIT type `error-context` at {path}")),
            Type::Id(raw_id) => {
                let id = resolve_alias_chain(self.resolve, raw_id);
                let def = &self.resolve.types[id];
                match &def.kind {
                    TypeDefKind::Record(_)
                    | TypeDefKind::Enum(_)
                    | TypeDefKind::Variant(_)
                    | TypeDefKind::Resource => {
                        let name = self.origin_to_name.get(&id).ok_or_else(|| {
                            format!("internal error: nominal WIT type at {path} was not registered")
                        })?;
                        if qualify_local {
                            Ok(format!("{}/{name}", self.namespace))
                        } else {
                            Ok(name.clone())
                        }
                    }
                    TypeDefKind::Handle(Handle::Own(res_id) | Handle::Borrow(res_id)) => {
                        let origin = resolve_alias_chain(self.resolve, *res_id);
                        let name = self.origin_to_name.get(&origin).ok_or_else(|| {
                            format!("internal error: WIT resource at {path} was not registered")
                        })?;
                        if qualify_local {
                            Ok(format!("{}/{name}", self.namespace))
                        } else {
                            Ok(name.clone())
                        }
                    }
                    TypeDefKind::Flags(flags) => Ok(flags_calcit_type(flags, path)?.to_owned()),
                    TypeDefKind::List(Type::U8) => Ok("Buffer".to_owned()),
                    TypeDefKind::List(inner) => Ok(format!(
                        "(List {})",
                        self.render_type_expr(*inner, qualify_local, path)?
                    )),
                    TypeDefKind::Option(inner) => Ok(format!(
                        "(Option {})",
                        self.render_type_expr(*inner, qualify_local, path)?
                    )),
                    TypeDefKind::Result(result) => {
                        let ok = match result.ok {
                            Some(ok) => self.render_type_expr(ok, qualify_local, path)?,
                            None => "Unit".to_owned(),
                        };
                        let err = match result.err {
                            Some(err) => self.render_type_expr(err, qualify_local, path)?,
                            None => "Unit".to_owned(),
                        };
                        Ok(format!("(Result {ok} {err})"))
                    }
                    TypeDefKind::Tuple(tuple) => {
                        let items = tuple
                            .types
                            .iter()
                            .map(|item| self.render_type_expr(*item, qualify_local, path))
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(format!("(Tuple {})", items.join(" ")))
                    }
                    TypeDefKind::Type(inner) => self.render_type_expr(*inner, qualify_local, path),
                    other => Err(format!(
                        "unsupported WIT type `{}` at {path}",
                        other.as_str()
                    )),
                }
            }
        }
    }

    fn render_nominal_def(&self, id: TypeId, calcit_name: &str) -> Result<RenderedDef, String> {
        let def = &self.resolve.types[id];
        let origin = format_type_origin(self.resolve, id);
        let doc = normalize_wit_doc(def.docs.contents.as_deref());
        match &def.kind {
            TypeDefKind::Record(record) => {
                let mut fields = Vec::with_capacity(record.fields.len());
                for field in &record.fields {
                    let tag = kebab(&field.name)?;
                    let ty = self.render_type_expr(
                        field.ty,
                        false,
                        &format!("{origin}.{}", field.name),
                    )?;
                    fields.push(format!("(:{tag} {ty})"));
                }
                Ok(RenderedDef {
                    doc,
                    code: format!("defstruct {calcit_name} {}", fields.join(" ")),
                    ffi: None,
                    schema: "StructDef".to_owned(),
                })
            }
            TypeDefKind::Enum(enumeration) => {
                let mut cases = Vec::with_capacity(enumeration.cases.len());
                for case in &enumeration.cases {
                    let tag = kebab(&case.name)?;
                    cases.push(format!("(:{tag})"));
                }
                Ok(RenderedDef {
                    doc,
                    code: format!("defenum {calcit_name} {}", cases.join(" ")),
                    ffi: None,
                    schema: "EnumDef".to_owned(),
                })
            }
            TypeDefKind::Variant(variant) => {
                let mut cases = Vec::with_capacity(variant.cases.len());
                for case in &variant.cases {
                    let tag = kebab(&case.name)?;
                    if let Some(payload) = case.ty {
                        let ty = self.render_type_expr(
                            payload,
                            false,
                            &format!("{origin}::{}", case.name),
                        )?;
                        cases.push(format!("(:{tag} {ty})"));
                    } else {
                        cases.push(format!("(:{tag})"));
                    }
                }
                Ok(RenderedDef {
                    doc,
                    code: format!("defenum {calcit_name} {}", cases.join(" ")),
                    ffi: None,
                    schema: "EnumDef".to_owned(),
                })
            }
            TypeDefKind::Resource => {
                let wit_resource_name = def
                    .name
                    .as_deref()
                    .ok_or_else(|| format!("WIT resource {origin} is missing a name"))?;
                let iface_id_str = resource_origin_interface(self.resolve, id, &origin)?;
                let doc = if doc.is_empty() {
                    format!("Opaque WIT resource handle for {iface_id_str}.{wit_resource_name}")
                } else {
                    doc
                };
                let ffi = format!(
                    "{{}} (:wasm $ {{}} (:interface {}) (:resource {}))",
                    cirru_string_literal(&iface_id_str),
                    cirru_string_literal(wit_resource_name)
                );
                Ok(RenderedDef {
                    doc,
                    code: format!("defstruct {calcit_name}"),
                    ffi: Some(ffi),
                    schema: "StructDef".to_owned(),
                })
            }
            other => Err(format!(
                "internal error: unexpected nominal WIT kind `{}` for {origin}",
                other.as_str()
            )),
        }
    }

    fn render_import_def(
        &self,
        iface_key: &str,
        symbol: &str,
        func: &Function,
        def_name: &str,
    ) -> Result<RenderedDef, String> {
        let fn_path = format!("{iface_key}#{symbol}");
        let mut param_names = Vec::with_capacity(func.params.len());
        let mut used_param_names = BTreeSet::new();
        let mut param_types = Vec::with_capacity(func.params.len());
        let mut own_params = Vec::new();

        for (index, param) in func.params.iter().enumerate() {
            let base_name = kebab(&param.name).unwrap_or_else(|_| format!("arg{index}"));
            let unique_name = if used_param_names.insert(base_name.clone()) {
                base_name
            } else {
                let candidate = format!("{base_name}-{index}");
                used_param_names.insert(candidate.clone());
                candidate
            };
            param_names.push(unique_name);

            if is_direct_owned_resource(self.resolve, param.ty) {
                own_params.push(index.to_string());
            }

            let ty = self.render_type_expr(
                param.ty,
                true,
                &format!("{fn_path}.params[{index}] ({})", param.name),
            )?;
            param_types.push(ty);
        }

        let return_type = match func.result {
            Some(result_ty) => {
                self.render_type_expr(result_ty, true, &format!("{fn_path}.result"))?
            }
            None => "Unit".to_owned(),
        };

        let code = format!(
            "defwasm-import {def_name} ({}) {} {}",
            param_names.join(" "),
            cirru_string_literal(iface_key),
            cirru_string_literal(symbol)
        );

        let mut schema_parts = vec!["Fn".to_owned()];
        schema_parts.extend(param_types);
        schema_parts.push(format!("(-> {return_type})"));
        if func.kind.is_async() {
            schema_parts.push("(:async)".to_owned());
        }
        let schema = schema_parts.join(" ");

        let ffi = if own_params.is_empty() {
            None
        } else {
            Some(format!(
                "{{}} (:wasm $ {{}} (:own-params $ [] {}))",
                own_params.join(" ")
            ))
        };

        let doc = normalize_wit_doc(func.docs.contents.as_deref());
        Ok(RenderedDef {
            doc,
            code,
            ffi,
            schema,
        })
    }
}

fn derive_import_def_name(resolve: &Resolve, func: &Function) -> Result<String, String> {
    match func.kind {
        FunctionKind::Freestanding | FunctionKind::AsyncFreestanding => kebab(&func.name),
        FunctionKind::Constructor(res_id) => {
            let res_name = resource_kebab_name(resolve, res_id)?;
            Ok(format!("{res_name}-new"))
        }
        FunctionKind::Method(res_id) | FunctionKind::AsyncMethod(res_id) => {
            let res_name = resource_kebab_name(resolve, res_id)?;
            let method_name = kebab(func.item_name())?;
            Ok(format!("{res_name}-{method_name}"))
        }
        FunctionKind::Static(res_id) | FunctionKind::AsyncStatic(res_id) => {
            let res_name = resource_kebab_name(resolve, res_id)?;
            let method_name = kebab(func.item_name())?;
            Ok(format!("{res_name}-{method_name}"))
        }
    }
}

fn resource_kebab_name(resolve: &Resolve, res_id: TypeId) -> Result<String, String> {
    let origin = resolve_alias_chain(resolve, res_id);
    let raw = resolve.types[origin]
        .name
        .as_deref()
        .ok_or_else(|| "WIT resource is missing a name".to_owned())?;
    kebab(raw)
}

fn resolve_alias_chain(resolve: &Resolve, mut id: TypeId) -> TypeId {
    let mut visited = BTreeSet::new();
    while visited.insert(id) {
        if let TypeDefKind::Type(Type::Id(next)) = resolve.types[id].kind {
            id = next;
        } else {
            break;
        }
    }
    id
}

fn is_direct_owned_resource(resolve: &Resolve, ty: Type) -> bool {
    let Type::Id(raw_id) = ty else {
        return false;
    };
    let id = resolve_alias_chain(resolve, raw_id);
    matches!(resolve.types[id].kind, TypeDefKind::Handle(Handle::Own(_)))
}

fn resource_origin_interface(
    resolve: &Resolve,
    res_id: TypeId,
    path: &str,
) -> Result<String, String> {
    let origin = resolve_alias_chain(resolve, res_id);
    match resolve.types[origin].owner {
        TypeOwner::Interface(iface_id) => resolve.id_of(iface_id).ok_or_else(|| {
            format!("WIT resource at {path} belongs to an interface without a canonical package id")
        }),
        _ => Err(format!(
            "WIT resource at {path} is not owned by a named WIT interface"
        )),
    }
}

fn flags_calcit_type(flags: &Flags, path: &str) -> Result<&'static str, String> {
    match flags.flags.len() {
        1..=8 => Ok("UInt8"),
        9..=16 => Ok("UInt16"),
        17..=32 => Ok("UInt32"),
        0 => Err(format!(
            "WIT flags at {path} must declare at least one flag"
        )),
        count => Err(format!(
            "unsupported WIT flags with {count} bits at {path}; Calcit Canonical ABI supports at most 32-bit flags"
        )),
    }
}

fn format_type_origin(resolve: &Resolve, id: TypeId) -> String {
    let def = &resolve.types[id];
    let name = def.name.as_deref().unwrap_or("<anonymous>");
    match def.owner {
        TypeOwner::Interface(iface_id) => match resolve.id_of(iface_id) {
            Some(iface) => format!("{iface}.{name}"),
            None => name.to_owned(),
        },
        TypeOwner::World(world_id) => format!("{}.{name}", resolve.worlds[world_id].name),
        TypeOwner::None => name.to_owned(),
    }
}

fn normalize_wit_doc(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn validate_calcit_namespace(namespace: &str) -> Result<(), String> {
    if namespace.is_empty()
        || namespace.starts_with('.')
        || namespace.ends_with('.')
        || namespace.contains("..")
        || !namespace
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(format!("invalid Calcit namespace: {namespace:?}"));
    }
    Ok(())
}

fn cirru_string_literal(value: &str) -> String {
    if value.is_empty() {
        return "|".to_owned();
    }
    let bare_safe = value.bytes().all(|byte| {
        byte.is_ascii_graphic()
            && !matches!(
                byte,
                b'"' | b'(' | b')' | b'$' | b',' | b';' | b'\\' | b'\''
            )
    });
    if bare_safe {
        format!("|{value}")
    } else {
        let mut escaped = String::with_capacity(value.len() + 4);
        escaped.push_str("\"|");
        for ch in value.chars() {
            match ch {
                '\\' => escaped.push_str("\\\\"),
                '"' => escaped.push_str("\\\""),
                '\n' => escaped.push_str("\\n"),
                '\r' => escaped.push_str("\\r"),
                '\t' => escaped.push_str("\\t"),
                other => escaped.push(other),
            }
        }
        escaped.push('"');
        escaped
    }
}

fn render_snapshot(
    namespace: &str,
    interfaces: &[String],
    defs: &BTreeMap<String, RenderedDef>,
) -> String {
    let package = namespace
        .split('.')
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or("generated");
    let iface_summary = interfaces.join(", ");
    let about = format!(
        "Machine-generated Snapshot by calcit-bindgen import-wit for {iface_summary}. Do not edit directly."
    );
    let description = format!("Typed Calcit Snapshot bindings for {iface_summary}.");

    let mut out = String::new();
    writeln!(
        out,
        "{{}}
  :about {}
  :package {}
  :entries $ {{}} $ :default
    {{}} (:description {})
      :init-fn '{namespace}/main!
      :mode :native
      :reload-fn '{namespace}/reload!
      :feature-policy $ {{}}
      :modules $ []
      :type-slots $ {{}}
  :files $ {{}} $ '{namespace}
    %{{}} 'FileEntry
      :ns $ %{{}} 'NsEntry (:doc |)
        :code $ quote $ ns {namespace}
      :defs $ {{}}",
        cirru_string_literal(&about),
        cirru_string_literal(package),
        cirru_string_literal(&description),
    )
    .expect("write to String");

    for (name, def) in defs {
        writeln!(
            out,
            "        '{name} $ %{{}} 'CodeEntry (:doc {})\n          :code $ quote $ {}\n          :examples $ []",
            cirru_string_literal(&def.doc),
            def.code
        )
        .expect("write to String");
        if let Some(ffi) = &def.ffi {
            writeln!(out, "          :ffi $ {ffi}").expect("write to String");
        }
        if def.schema.contains(' ') {
            writeln!(out, "          :schema $ quote $ {}", def.schema).expect("write to String");
        } else {
            writeln!(out, "          :schema $ quote {}", def.schema).expect("write to String");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_cirru_string_literal_quotes_colons_and_spaces() {
        assert_eq!(cirru_string_literal(""), "|");
        assert_eq!(cirru_string_literal("bucket"), "|bucket");
        assert_eq!(
            cirru_string_literal("[method]bucket.get"),
            "|[method]bucket.get"
        );
        assert_eq!(
            cirru_string_literal("demo:kv/store@0.1.0"),
            "|demo:kv/store@0.1.0"
        );
        assert_eq!(cirru_string_literal("hello world"), "\"|hello world\"");
    }
}
