//! Validate the value layouts used by Calcit before embedding an external WIT world.
use crate::{ComponentDirection, ComponentDocument, wit};
use std::{collections::HashSet, path::Path};
use wit_parser::{Function, Resolve, Type, TypeDefKind, WorldId, WorldItem};

pub fn validate_external_wit(document: &ComponentDocument, path: &Path) -> Result<(), String> {
    let mut actual = Resolve::default();
    let package = actual
        .push_str("calcit.wit", &wit::render_component(document)?)
        .map_err(|e| format!("generated WIT: {e:#}"))?;
    let world = actual
        .select_world(&[package], None)
        .map_err(|e| e.to_string())?;
    let mut external = Resolve::default();
    let (package, _) = external
        .push_path(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?;
    let target = external
        .select_world(&[package], None)
        .map_err(|e| format!("select external world: {e:#}"))?;
    let aliases = wit::component_import_aliases(document)?;
    let mut checked = HashSet::new();
    for binding in &document.definitions {
        let module = binding
            .module
            .as_deref()
            .filter(|_| binding.direction == ComponentDirection::Import);
        let generated_module = module
            .and_then(|name| aliases.get(name))
            .map(|name| name.trim_start_matches('%'));
        let symbol = &binding.symbol;
        let left = function(&actual, world, generated_module, symbol)?;
        let right = function(&external, target, module, symbol)?;
        if left.kind != right.kind || left.params.len() != right.params.len() {
            return Err(format!(
                "{}: incompatible invocation or parameter count for {symbol}",
                binding.id
            ));
        }
        for (index, (a, b)) in left.params.iter().zip(&right.params).enumerate() {
            compare(&actual, Some(a.ty), &external, Some(b.ty), &mut checked)
                .map_err(|e| format!("{}.parameters[{index}]: {e}", binding.id))?;
        }
        compare(&actual, left.result, &external, right.result, &mut checked)
            .map_err(|e| format!("{}.result: {e}", binding.id))?;
    }
    Ok(())
}

fn function<'a>(
    resolve: &'a Resolve,
    world: WorldId,
    module: Option<&str>,
    symbol: &str,
) -> Result<&'a Function, String> {
    let world = &resolve.worlds[world];
    if let Some(module) = module {
        for (key, item) in &world.imports {
            if resolve.name_world_key(key) == module
                && let WorldItem::Interface { id, .. } = item
            {
                return resolve.interfaces[*id]
                    .functions
                    .get(symbol)
                    .ok_or_else(|| format!("missing import {module}/{symbol}"));
            }
        }
        Err(format!("missing imported interface {module} for {symbol}"))
    } else {
        world
            .exports
            .iter()
            .find_map(|(key, item)| match item {
                WorldItem::Function(f) if resolve.name_world_key(key) == symbol => Some(f),
                _ => None,
            })
            .ok_or_else(|| format!("missing exported function {symbol}"))
    }
}

fn unalias(resolve: &Resolve, mut ty: Type) -> Type {
    while let Type::Id(id) = ty
        && let TypeDefKind::Type(base) = resolve.types[id].kind
    {
        ty = base;
    }
    ty
}

fn compare(
    a: &Resolve,
    left: Option<Type>,
    b: &Resolve,
    right: Option<Type>,
    checked: &mut HashSet<(Type, Type)>,
) -> Result<(), String> {
    let (Some(left), Some(right)) = (left, right) else {
        return if left.is_none() == right.is_none() {
            Ok(())
        } else {
            Err("value present on only one side".into())
        };
    };
    let pair = (unalias(a, left), unalias(b, right));
    if checked.contains(&pair) {
        return Ok(());
    }
    let mut child = |x, y| compare(a, x, b, y, checked);
    match pair {
        (Type::Id(x), Type::Id(y)) => match (&a.types[x].kind, &b.types[y].kind) {
            (TypeDefKind::Record(x), TypeDefKind::Record(y)) => {
                if x.fields.len() != y.fields.len() {
                    return Err("different record field counts".into());
                }
                for (i, (x, y)) in x.fields.iter().zip(&y.fields).enumerate() {
                    if x.name != y.name {
                        return Err(format!(
                            "record field {i}: Calcit uses '{}', external WIT uses '{}'",
                            x.name, y.name
                        ));
                    }
                    child(Some(x.ty), Some(y.ty)).map_err(|e| format!("field {}: {e}", x.name))?;
                }
            }
            (TypeDefKind::Variant(x), TypeDefKind::Variant(y)) => {
                if x.cases.len() != y.cases.len() {
                    return Err("different variant case counts".into());
                }
                for (i, (x, y)) in x.cases.iter().zip(&y.cases).enumerate() {
                    if x.name != y.name {
                        return Err(format!(
                            "variant case {i}: Calcit uses '{}', external WIT uses '{}'",
                            x.name, y.name
                        ));
                    }
                    child(x.ty, y.ty).map_err(|e| format!("case {}: {e}", x.name))?;
                }
            }
            (TypeDefKind::Enum(x), TypeDefKind::Enum(y))
                if x.cases
                    .iter()
                    .map(|c| &c.name)
                    .eq(y.cases.iter().map(|c| &c.name)) => {}
            (TypeDefKind::List(x), TypeDefKind::List(y))
            | (TypeDefKind::Option(x), TypeDefKind::Option(y)) => child(Some(*x), Some(*y))?,
            (TypeDefKind::Tuple(x), TypeDefKind::Tuple(y)) if x.types.len() == y.types.len() => {
                for (x, y) in x.types.iter().zip(&y.types) {
                    child(Some(*x), Some(*y))?;
                }
            }
            (TypeDefKind::Result(x), TypeDefKind::Result(y)) => {
                child(x.ok, y.ok)?;
                child(x.err, y.err)?;
            }
            (TypeDefKind::Stream(x), TypeDefKind::Stream(y))
            | (TypeDefKind::Future(x), TypeDefKind::Future(y)) => child(*x, *y)?,
            (x, y) => {
                return Err(format!(
                    "incompatible WIT types: {} and {}",
                    x.as_str(),
                    y.as_str()
                ));
            }
        },
        (x, y) if x == y => {}
        (x, y) => return Err(format!("incompatible WIT types: {x:?} and {y:?}")),
    }
    checked.insert(pair);
    Ok(())
}
