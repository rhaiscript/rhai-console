use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use rhai::{Engine, Module};
use serde::Deserialize;

use crate::color::Style;
use crate::Error;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleMetadata {
    #[serde(default)]
    modules: BTreeMap<String, ModuleMetadata>,
    #[serde(default)]
    custom_types: Vec<CustomTypeMetadata>,
    #[serde(default)]
    functions: Vec<FunctionMetadata>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomTypeMetadata {
    type_name: String,
    display_name: String,
}

#[derive(Deserialize)]
struct FunctionMetadata {
    name: String,
    signature: String,
    access: rhai::FnAccess,
    namespace: rhai::FnNamespace,
    #[serde(default)]
    params: Vec<ParameterMetadata>,
}

#[derive(Deserialize)]
struct ParameterMetadata {
    #[serde(rename = "type")]
    type_name: Option<String>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Member {
    pub receiver: Option<String>,
    pub signature: String,
}

impl FunctionMetadata {
    fn receiver_type(&self, metadata: &ModuleMetadata) -> Option<String> {
        let name = self.params.first()?.type_name.as_deref()?.trim();
        let name = name
            .strip_prefix("&mut ")
            .or_else(|| name.strip_prefix('&'))
            .unwrap_or(name)
            .trim();
        if name.is_empty() {
            return None;
        }
        Some(
            metadata
                .custom_types
                .iter()
                .find(|ty| ty.type_name == name || ty.display_name == name)
                .map_or(name, |ty| ty.display_name.as_str())
                .to_string(),
        )
    }

    fn has_custom_mutable_receiver(&self, type_mapper: &Engine) -> bool {
        let Some(receiver) = self
            .params
            .first()
            .and_then(|param| param.type_name.as_deref())
        else {
            return false;
        };
        let Some(type_name) = receiver.trim().strip_prefix("&mut ") else {
            return false;
        };
        let type_name = type_name.trim();
        let mapped = type_mapper.map_type_name(type_name);
        !matches!(
            mapped,
            "()" | "bool"
                | "char"
                | "i32"
                | "i64"
                | "int"
                | "f32"
                | "f64"
                | "float"
                | "decimal"
                | "string"
                | "String"
                | "std::string::String"
                | "array"
                | "blob"
                | "map"
                | "timestamp"
                | "range"
                | "range="
                | "Fn"
                | "Dynamic"
        ) && type_name != std::any::type_name::<rhai::Dynamic>()
            && type_name != std::any::type_name::<rhai::Dynamic>().trim_start_matches("rhai::")
    }
}

pub(super) fn format_module_listing(
    modules: &[(&'static str, Module)],
    style: Style,
) -> crate::Result<String> {
    let type_mapper = Engine::new_raw();
    let mut metadata_engine = Engine::new_raw();
    for (index, (_, module)) in modules.iter().enumerate() {
        metadata_engine.register_static_module(format!("module_{index}"), module.clone().into());
    }
    let metadata: ModuleMetadata =
        serde_json::from_str(&metadata_engine.gen_fn_metadata_to_json(false)?)?;
    let mut out = String::new();
    let mut first = true;
    for (index, (ns, _)) in modules.iter().enumerate() {
        let metadata = metadata
            .modules
            .get(&format!("module_{index}"))
            .ok_or_else(|| Error::Metadata(format!("missing metadata for module {ns}")))?;
        let names: BTreeSet<(&str, bool)> =
            qualified_function_names(metadata, &metadata_engine, &type_mapper)
                .into_iter()
                .map(|name| (name, false))
                .chain(
                    metadata
                        .custom_types
                        .iter()
                        .map(|t| (t.display_name.as_str(), true)),
                )
                .collect();
        if names.is_empty() {
            continue;
        }
        if !first {
            out.push('\n');
        }
        for (name, is_type) in names {
            let kind = if is_type { "type " } else { "" };
            writeln!(out, "  {}{}", kind, style.ident(&format!("{ns}::{name}"))).ok();
        }
        first = false;
    }
    Ok(out)
}

#[cfg(test)]
fn module_signatures(module: &Module) -> crate::Result<Vec<String>> {
    let metadata = module_metadata(module)?;
    let metadata = metadata
        .modules
        .get("module")
        .ok_or_else(|| Error::Metadata("missing module metadata for completions".to_string()))?;
    module_signatures_with_metadata(module, metadata)
}

pub(super) fn module_completion_signatures(
    module: &Module,
) -> crate::Result<(Vec<String>, Vec<Member>)> {
    let metadata = module_metadata(module)?;
    let metadata = metadata
        .modules
        .get("module")
        .ok_or_else(|| Error::Metadata("missing module metadata for completions".to_string()))?;

    let compile_engine = Engine::new_raw();
    let type_mapper = Engine::new_raw();
    let callable_names = qualified_function_names(metadata, &compile_engine, &type_mapper);
    let mut members = BTreeSet::new();
    let has_array_type = metadata
        .custom_types
        .iter()
        .any(|ty| ty.display_name == "Array");
    let has_map_type = metadata
        .custom_types
        .iter()
        .any(|ty| ty.display_name == "Map");
    for function in &metadata.functions {
        if function.access != rhai::FnAccess::Public
            || function.namespace != rhai::FnNamespace::Global
        {
            continue;
        }
        if let Some(property) = function
            .name
            .strip_prefix("get$")
            .or_else(|| function.name.strip_prefix("set$"))
        {
            if is_identifier(property) {
                members.insert(Member {
                    receiver: function.receiver_type(metadata),
                    signature: property.to_string(),
                });
            }
        } else if function.has_custom_mutable_receiver(&type_mapper)
            && is_callable_name(&function.name, &compile_engine)
        {
            let signature = prettify_with_custom_types(
                &function.signature,
                has_array_type,
                has_map_type,
                &type_mapper,
            );
            members.insert(Member {
                receiver: function.receiver_type(metadata),
                signature: omit_first_parameter(&signature),
            });
        }
    }

    let mut functions = Vec::new();
    for signature in module_signatures_with_metadata(module, metadata)? {
        let name = signature_name(&signature);
        if callable_names.contains(name) {
            functions.push(signature.clone());
        }
    }

    Ok((functions, members.into_iter().collect()))
}

fn module_metadata(module: &Module) -> crate::Result<ModuleMetadata> {
    let mut metadata_engine = Engine::new_raw();
    metadata_engine.register_static_module("module", module.clone().into());
    Ok(serde_json::from_str(
        &metadata_engine.gen_fn_metadata_to_json(false)?,
    )?)
}

fn module_signatures_with_metadata(
    module: &Module,
    metadata: &ModuleMetadata,
) -> crate::Result<Vec<String>> {
    let has_array_type = metadata
        .custom_types
        .iter()
        .any(|ty| ty.display_name == "Array");
    let has_map_type = metadata
        .custom_types
        .iter()
        .any(|ty| ty.display_name == "Map");
    let type_mapper = Engine::new_raw();
    let mut sigs: Vec<String> = module
        .gen_fn_signatures_with_mapper(|t| t.into())
        .map(|sig| prettify_with_custom_types(&sig, has_array_type, has_map_type, &type_mapper))
        .collect();
    sigs.sort();
    Ok(sigs)
}

fn qualified_function_names<'a>(
    metadata: &'a ModuleMetadata,
    compile_engine: &Engine,
    type_mapper: &Engine,
) -> BTreeSet<&'a str> {
    metadata
        .functions
        .iter()
        .filter(|function| function.access == rhai::FnAccess::Public)
        .filter(|function| {
            function.namespace != rhai::FnNamespace::Global
                || !function.has_custom_mutable_receiver(type_mapper)
        })
        .filter(|function| is_callable_name(&function.name, compile_engine))
        .map(|function| function.name.as_str())
        .collect()
}

fn is_callable_name(name: &str, engine: &Engine) -> bool {
    is_identifier(name) && engine.compile_expression(format!("{name}()")).is_ok()
}

fn is_identifier(name: &str) -> bool {
    name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && name.bytes().any(|c| c.is_ascii_alphabetic())
}

fn signature_name(signature: &str) -> &str {
    signature.split('(').next().unwrap_or(signature).trim()
}

#[cfg(test)]
fn prettify(sig: &str) -> String {
    prettify_with_custom_types(sig, false, false, &Engine::new_raw())
}

fn prettify_with_custom_types(
    sig: &str,
    has_array_type: bool,
    has_map_type: bool,
    type_mapper: &Engine,
) -> String {
    let sig = replace_type_aliases(
        &sig.trim().replace("rhai::", ""),
        has_array_type,
        has_map_type,
        type_mapper,
    );
    let Some(open) = sig.find('(') else {
        return sig;
    };
    let sig = omit_mut_first_parameter(&sig, open);
    let Some(close) = find_close_paren(&sig, open) else {
        return sig;
    };
    let Some(return_type) = sig[close + 1..].strip_prefix(" -> ") else {
        return sig;
    };
    let return_type = result_success_type(return_type)
        .unwrap_or(return_type)
        .trim();
    if matches!(return_type, "()" | "Dynamic") {
        sig[..=close].to_string()
    } else {
        format!("{} -> {return_type}", &sig[..=close])
    }
}

fn find_close_paren(sig: &str, open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    sig[open..].char_indices().find_map(|(i, c)| match c {
        '(' => {
            depth += 1;
            None
        }
        ')' => {
            depth -= 1;
            (depth == 0).then_some(open + i)
        }
        _ => None,
    })
}

fn replace_type_aliases(
    sig: &str,
    has_array_type: bool,
    has_map_type: bool,
    type_mapper: &Engine,
) -> String {
    let mut aliases = Vec::new();
    let integer_type = type_mapper.map_type_name("INT");
    let float_type = type_mapper.map_type_name("FLOAT");
    let params_start = sig.find('(').unwrap_or(sig.len());
    let aliases_to_replace = [
        ("INT", "int", true),
        ("FLOAT", "float", true),
        (integer_type, "int", integer_type != "INT"),
        (float_type, "float", float_type != "FLOAT"),
        ("&str", "string", true),
        ("Array", "array", !has_array_type),
        ("Map", "map", !has_map_type),
    ];
    for (name, replacement, should_replace) in aliases_to_replace {
        if !should_replace {
            continue;
        }
        aliases.extend(sig.match_indices(name).filter_map(|(index, _)| {
            let end = index + name.len();
            let after = sig[end..].trim_start();
            let is_parameter_name = after.starts_with(':') && !after.starts_with("::");
            let is_type = index > params_start
                && !is_parameter_name
                && (index == 0 || !is_identifier_byte(sig.as_bytes()[index - 1]))
                && (end == sig.len() || !is_identifier_byte(sig.as_bytes()[end]));
            is_type.then_some((index, end, replacement))
        }));
    }
    aliases.sort_unstable_by_key(|(index, _, _)| *index);

    let mut result = String::with_capacity(sig.len());
    let mut position = 0;
    for (index, end, replacement) in aliases {
        result.push_str(&sig[position..index]);
        result.push_str(replacement);
        position = end;
    }
    if position == 0 {
        sig.to_string()
    } else {
        result.push_str(&sig[position..]);
        result
    }
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn omit_mut_first_parameter(sig: &str, open: usize) -> String {
    let Some(close) = find_close_paren(sig, open) else {
        return sig.to_string();
    };
    let args_start = open + 1;
    if args_start == close {
        return sig.to_string();
    }

    let args = &sig[args_start..close];
    let args_end = first_parameter_end(args).unwrap_or(args.len());
    let first = &args[..args_end];
    let trimmed = first.trim();
    let display = if let Some(ty) = trimmed.strip_prefix("&mut ") {
        ty.to_string()
    } else if let Some((name, ty)) = trimmed.split_once(':') {
        let Some(ty) = ty.trim().strip_prefix("&mut ") else {
            return sig.to_string();
        };
        format!("{name}: {ty}")
    } else {
        return sig.to_string();
    };
    format!(
        "{}{display}{}{}",
        &sig[..args_start],
        &args[args_end..],
        &sig[close..]
    )
}

fn omit_first_parameter(sig: &str) -> String {
    let Some(open) = sig.find('(') else {
        return sig.to_string();
    };
    let Some(close) = find_close_paren(sig, open) else {
        return sig.to_string();
    };
    let args = &sig[open + 1..close];
    let Some(first_end) = first_parameter_end(args) else {
        return format!("{}{}", &sig[..open + 1], &sig[close..]);
    };
    format!(
        "{}{}{}",
        &sig[..open + 1],
        &args[first_end + 1..],
        &sig[close..]
    )
}

fn first_parameter_end(args: &str) -> Option<usize> {
    let mut angle = 0_usize;
    let mut paren = 0_usize;
    let mut bracket = 0_usize;
    let mut brace = 0_usize;
    args.char_indices().find_map(|(index, ch)| {
        match ch {
            '<' => angle += 1,
            '>' if angle > 0 => angle -= 1,
            '(' => paren += 1,
            ')' if paren > 0 => paren -= 1,
            '[' => bracket += 1,
            ']' if bracket > 0 => bracket -= 1,
            '{' => brace += 1,
            '}' if brace > 0 => brace -= 1,
            ',' if angle == 0 && paren == 0 && bracket == 0 && brace == 0 => {
                return Some(index);
            }
            _ => {}
        }
        None
    })
}

fn result_success_type(return_type: &str) -> Option<&str> {
    let return_type = return_type.trim();
    if return_type == "RhaiResult" {
        return Some("Dynamic");
    }
    let open = return_type.find('<')?;
    let name = return_type[..open].trim();
    if !matches!(
        name,
        "Result" | "std::result::Result" | "core::result::Result" | "RhaiResultOf"
    ) {
        return None;
    }
    let mut stack = Vec::new();
    let mut separator = None;
    for (i, c) in return_type[open..].char_indices() {
        match c {
            '<' | '(' | '[' | '{' => stack.push(c),
            '>' if i > 0 && return_type.as_bytes()[open + i - 1] == b'-' => {}
            '>' | ')' | ']' | '}' => {
                let expected = match c {
                    '>' => '<',
                    ')' => '(',
                    ']' => '[',
                    '}' => '{',
                    _ => unreachable!(),
                };
                if stack.pop() != Some(expected) {
                    return None;
                }
                if stack.is_empty() {
                    if open + i + 1 != return_type.len() {
                        return None;
                    }
                    let success = return_type[open + 1..separator.unwrap_or(open + i)].trim();
                    if success.is_empty()
                        || separator
                            .is_some_and(|comma| return_type[comma + 1..open + i].trim().is_empty())
                    {
                        return None;
                    }
                    return Some(success);
                }
            }
            ',' if stack.len() == 1 && separator.replace(open + i).is_some() => return None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prettify_strips_dynamic_return() {
        assert_eq!(prettify("list() -> Dynamic"), "list()");
        assert_eq!(prettify("find(id: i64) -> Dynamic"), "find(id: int)");
    }

    #[test]
    fn prettify_strips_rhai_namespace_prefix() {
        assert_eq!(
            prettify("find(sku: rhai::ImmutableString) -> Dynamic"),
            "find(sku: ImmutableString)"
        );
    }

    #[test]
    fn prettify_omits_mutability_from_only_the_first_parameter() {
        assert_eq!(
            prettify("name(sheet: &mut Worksheet) -> String"),
            "name(sheet: Worksheet) -> String"
        );
        assert_eq!(
            prettify("append(&mut Array, value: &mut String)"),
            "append(array, value: &mut String)"
        );
        assert_eq!(
            prettify("update(sheet: &mut Map<String, Vec<i64>>, value: i64)"),
            "update(sheet: map<String, Vec<int>>, value: int)"
        );
        assert_eq!(
            prettify("read(sheet: &Worksheet, other: &mut Worksheet)"),
            "read(sheet: &Worksheet, other: &mut Worksheet)"
        );
    }

    #[test]
    fn prettify_maps_rhai_integer_and_float_aliases() {
        assert_eq!(
            prettify("sum(value: INT, factor: FLOAT) -> INT"),
            "sum(value: int, factor: float) -> int"
        );
        assert_eq!(
            prettify("list(values: Array<INT>) -> FLOAT"),
            "list(values: array<int>) -> float"
        );
        assert_eq!(prettify("INTENT(value: INT)"), "INTENT(value: int)");
        assert_eq!(
            prettify("greet(name: &str) -> &str"),
            "greet(name: string) -> string"
        );
        assert_eq!(
            prettify("lookup(items: &mut Array, fields: Map, id: i64)"),
            "lookup(items: array, fields: map, id: int)"
        );
        assert_eq!(
            prettify("nested(values: Array<Map<i64, &str>>)"),
            "nested(values: array<map<int, string>>)"
        );
    }

    #[test]
    fn signatures_use_configured_rhai_numeric_types() {
        let mapper = Engine::new_raw();
        let integer_type = std::any::type_name::<rhai::INT>();
        let float_type = mapper.map_type_name("FLOAT");
        let signature =
            format!("convert(value: {integer_type}, factor: {float_type}) -> {float_type}");
        assert_eq!(
            prettify(&signature),
            "convert(value: int, factor: float) -> float"
        );

        let other_integer = if integer_type == "i64" { "i32" } else { "i64" };
        let other_float = if float_type == "f64" { "f32" } else { "f64" };
        let signature = format!("other(value: {other_integer}) -> {other_float}");
        assert_eq!(prettify(&signature), signature);
        let signature = format!("{integer_type}({integer_type}: {integer_type}) -> {float_type}");
        assert_eq!(
            prettify(&signature),
            format!("{integer_type}({integer_type}: int) -> float")
        );

        let mut module = Module::new();
        let params = [format!("value: {integer_type}"), integer_type.to_string()];
        rhai::FuncRegistration::new("identity")
            .with_params_info(params)
            .set_into_module(&mut module, |value: rhai::INT| value);
        assert_eq!(
            module_signatures(&module).unwrap(),
            vec!["identity(value: int) -> int"]
        );
    }

    #[test]
    fn prettify_leaves_unrelated_signatures_alone() {
        assert_eq!(prettify("foo(x: i64) -> i64"), "foo(x: int) -> int");
    }

    #[test]
    fn prettify_unwraps_fallible_return_types() {
        assert_eq!(
            prettify("get(x: Result<i64, Error>) -> Result<String, Box<EvalAltResult>>"),
            "get(x: Result<int, Error>) -> String"
        );
        assert_eq!(prettify("clear() -> Result<(), Error>"), "clear()");
        assert_eq!(prettify("clear() -> ()"), "clear()");
        assert_eq!(
            prettify("find() -> Result<Map<String, Vec<i64>>, Error>"),
            "find() -> map<String, Vec<int>>"
        );
        assert_eq!(
            prettify("pair() -> std::result::Result<(i64, String), Error>"),
            "pair() -> (int, String)"
        );
        assert_eq!(prettify("get() -> RhaiResultOf<i64>"), "get() -> int");
        assert_eq!(prettify("get() -> RhaiResult"), "get()");
        assert_eq!(
            prettify("get() -> Result<rhai::Dynamic, Box<rhai::EvalAltResult>>"),
            "get()"
        );
        assert_eq!(
            prettify("apply(f: fn(i64) -> bool) -> Result<fn(i64) -> bool, Error>"),
            "apply(f: fn(int) -> bool) -> fn(int) -> bool"
        );
    }

    #[test]
    fn prettify_preserves_non_results_and_malformed_results() {
        for signature in [
            "get() -> Option<Result<int, Error>>",
            "get() -> Result<Vec<int>, Error",
            "get() -> Result<int, >",
            "get() -> Result<int, Error, Other>",
        ] {
            assert_eq!(prettify(signature), signature);
        }
    }

    #[test]
    fn completions_display_unwrapped_plugin_return_types() {
        let mut module = Module::new();
        rhai::FuncRegistration::new("find")
            .with_params_info(["id: i64", "Result<String, Box<EvalAltResult>>"])
            .set_into_module(
                &mut module,
                |_: i64| -> Result<String, Box<rhai::EvalAltResult>> { Ok(String::new()) },
            );
        rhai::FuncRegistration::new("clear")
            .with_params_info(["Result<(), Box<EvalAltResult>>"])
            .set_into_module(&mut module, || -> Result<(), Box<rhai::EvalAltResult>> {
                Ok(())
            });
        assert_eq!(
            module_signatures(&module).unwrap(),
            vec!["clear()", "find(id: int) -> String"]
        );
    }

    #[test]
    fn module_signatures_preserve_array_and_map_custom_types() {
        #[derive(Clone)]
        struct CustomArray;
        #[derive(Clone)]
        struct CustomMap;
        let mut module = Module::new();
        module.set_custom_type::<CustomArray>("Array");
        module.set_custom_type::<CustomMap>("Map");
        rhai::FuncRegistration::new("use_array")
            .with_params_info(["items: Array"])
            .set_into_module(
                &mut module,
                |_: i64| -> Result<(), Box<rhai::EvalAltResult>> { Ok(()) },
            );
        rhai::FuncRegistration::new("use_map")
            .with_params_info(["items: Map"])
            .set_into_module(
                &mut module,
                |_: i64| -> Result<(), Box<rhai::EvalAltResult>> { Ok(()) },
            );

        assert_eq!(
            module_signatures(&module).unwrap(),
            vec!["use_array(items: Array)", "use_map(items: Map)"]
        );
    }

    #[test]
    fn module_completions_match_help_and_separate_dot_members() {
        #[derive(Clone)]
        struct Widget(i64);

        let mut module = Module::new();
        module.set_custom_type::<Widget>("Widget");
        module.set_native_fn("consume", |_: Widget| Ok(()));
        module.set_native_fn("internal_mut", |_: &mut Widget| Ok(()));
        module.set_getter_fn("value", |widget: &mut Widget| Ok(widget.0));
        module.set_setter_fn("value", |widget: &mut Widget, value: i64| {
            widget.0 = value;
            Ok(())
        });
        rhai::FuncRegistration::new("refresh")
            .in_global_namespace()
            .with_params_info(["widget: &mut Widget", "()"])
            .set_into_module(&mut module, |_: &mut Widget| ());
        rhai::FuncRegistration::new("string_length")
            .in_global_namespace()
            .with_params_info(["text: &mut String", "()"])
            .set_into_module(&mut module, |text: &mut String| text.len() as i64);

        let help = format_module_listing(&[("items", module.clone())], Style::none()).unwrap();
        let help_functions: BTreeSet<_> = help
            .lines()
            .filter_map(|line| line.trim().strip_prefix("items::"))
            .collect();
        let (functions, members) = module_completion_signatures(&module).unwrap();
        let completion_functions: BTreeSet<_> = functions
            .iter()
            .map(|signature| signature_name(signature))
            .collect();

        assert_eq!(completion_functions, help_functions);
        assert!(members.contains(&Member {
            receiver: None,
            signature: "value".to_string(),
        }));
        assert!(
            members.contains(&Member {
                receiver: Some("Widget".to_string()),
                signature: "refresh()".to_string(),
            }),
            "members: {members:?}"
        );
        assert!(!members
            .iter()
            .any(|member| member.signature.starts_with("string_length")));
        assert!(!members
            .iter()
            .any(|member| member.signature.starts_with("internal_mut")));
    }

    #[test]
    fn module_signatures_are_sorted_and_keep_overloads() {
        let mut m = Module::new();
        rhai::FuncRegistration::new("list")
            .with_params_info(["i64"])
            .set_into_module(&mut m, || -> Result<i64, Box<rhai::EvalAltResult>> {
                Ok(0)
            });
        rhai::FuncRegistration::new("get")
            .with_params_info(["i64", "i64"])
            .set_into_module(&mut m, |_: i64| -> Result<i64, Box<rhai::EvalAltResult>> {
                Ok(0)
            });
        rhai::FuncRegistration::new("get")
            .with_params_info(["rhai::ImmutableString", "i64"])
            .set_into_module(
                &mut m,
                |_: rhai::ImmutableString| -> Result<i64, Box<rhai::EvalAltResult>> { Ok(0) },
            );

        let sigs = module_signatures(&m).unwrap();
        assert_eq!(sigs.len(), 3, "got: {sigs:?}");
        let mut sorted = sigs.clone();
        sorted.sort();
        assert_eq!(sigs, sorted);
        assert!(
            sigs.iter().any(|s| s.contains("ImmutableString")),
            "got: {sigs:?}"
        );
        assert!(!sigs.iter().any(|s| s.contains("rhai::")), "got: {sigs:?}");
    }
}
