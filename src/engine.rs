use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use rhai::{Engine, Module};
use serde::Deserialize;

use crate::color::{ColorChoice, Stream, Style};
use crate::console::Command;
use crate::directives;
use crate::Error;

pub(crate) type ModuleBuilder<S> = Box<dyn FnOnce(&mut Module, S) + Send>;

#[derive(Default)]
pub(crate) struct Completions {
    pub modules: Vec<(&'static str, Vec<String>)>,
    pub globals: Vec<String>,
}

pub(crate) fn build<S>(
    mut engine: Engine,
    state: S,
    builders: Vec<(&'static str, ModuleBuilder<S>)>,
    intro: Option<&str>,
    color: ColorChoice,
    commands: &[Command],
) -> crate::Result<(Engine, String, Completions)>
where
    S: Clone + Send + Sync + 'static,
{
    let mut modules: Vec<(&'static str, Module)> = Vec::with_capacity(builders.len());
    for (name, builder) in builders {
        let mut m = Module::new();
        builder(&mut m, state.clone());
        modules.push((name, m));
    }

    let help = build_help(&modules, intro, color.style_for(Stream::Stdout), commands)?;

    let completions = Completions {
        modules: modules
            .iter()
            .map(|(ns, m)| (*ns, module_signatures(m)))
            .collect(),
        globals: vec!["help()".to_string()],
    };

    for (name, module) in modules {
        engine.register_static_module(name, module.into());
    }

    let help_for_fn = help.clone();
    engine.register_fn("help", move || println!("{help_for_fn}"));

    Ok((engine, help, completions))
}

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
    display_name: String,
}

#[derive(Deserialize)]
struct FunctionMetadata {
    name: String,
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

impl FunctionMetadata {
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

fn module_signatures(module: &Module) -> Vec<String> {
    let mut sigs: Vec<String> = module
        .gen_fn_signatures_with_mapper(|t| t.into())
        .map(|sig| prettify(&sig))
        .collect();
    sigs.sort();
    sigs
}

fn format_directives_block(style: Style, commands: &[Command]) -> String {
    let width = directives::ALL
        .iter()
        .map(|d| d.name.len())
        .chain(commands.iter().map(|c| c.name.len()))
        .max()
        .unwrap_or(0);
    let mut out = format!("{}\n", style.heading("REPL directives:"));
    let builtins = directives::ALL
        .iter()
        .filter(|d| d.name != directives::QUIT.name)
        .map(|d| (d.name, d.description));
    let custom = commands
        .iter()
        .map(|c| (c.name.as_str(), c.description.as_str()));
    let quit = std::iter::once((directives::QUIT.name, directives::QUIT.description));
    for (name, description) in builtins.chain(custom).chain(quit) {
        let pad = " ".repeat(width.saturating_sub(name.len()));
        writeln!(
            out,
            "  {}{}  {}",
            style.ident(&format!(":{name}")),
            pad,
            description
        )
        .ok();
    }
    out
}

fn build_help(
    modules: &[(&'static str, Module)],
    intro: Option<&str>,
    style: Style,
    commands: &[Command],
) -> crate::Result<String> {
    let mut out = String::new();
    if let Some(s) = intro {
        out.push_str(s);
        if !s.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&format_directives_block(style, commands));
    writeln!(out, "\n{}", style.heading("Available modules:")).ok();
    let type_mapper = Engine::new_raw();
    let mut metadata_engine = Engine::new_raw();
    for (index, (_, module)) in modules.iter().enumerate() {
        metadata_engine.register_static_module(format!("module_{index}"), module.clone().into());
    }
    let metadata: ModuleMetadata =
        serde_json::from_str(&metadata_engine.gen_fn_metadata_to_json(false)?)?;
    let mut first = true;
    for (index, (ns, _)) in modules.iter().enumerate() {
        let metadata = metadata
            .modules
            .get(&format!("module_{index}"))
            .ok_or_else(|| Error::Metadata(format!("missing metadata for module {ns}")))?;
        let names: BTreeSet<(&str, bool)> = metadata
            .functions
            .iter()
            .filter(|f| f.access == rhai::FnAccess::Public)
            .filter(|f| {
                f.namespace != rhai::FnNamespace::Global
                    || !f.has_custom_mutable_receiver(&type_mapper)
            })
            .filter(|f| {
                f.name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && f.name.bytes().any(|c| c.is_ascii_alphabetic())
            })
            .filter(|f| {
                metadata_engine
                    .compile_expression(format!("{}()", f.name))
                    .is_ok()
            })
            .map(|f| (f.name.as_str(), false))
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

fn prettify(sig: &str) -> String {
    let mut s = sig.trim().to_string();
    if let Some(stripped) = s.strip_suffix(" -> Dynamic") {
        s = stripped.to_string();
    }
    s.replace("rhai::", "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::Module;

    #[derive(Clone)]
    struct Worksheet;

    #[rhai::export_module]
    mod worksheet_plugin {
        use super::Worksheet;
        use rhai::plugin::*;
        use rhai::Array;

        #[rhai_fn(global)]
        pub fn name(_: &mut Worksheet) -> String {
            String::new()
        }

        pub fn append(values: &mut Array) {
            values.push(42_i64.into());
        }

        pub fn internal_name(_: &mut Worksheet) -> String {
            String::new()
        }
    }

    #[test]
    fn prettify_strips_dynamic_return() {
        assert_eq!(prettify("list() -> Dynamic"), "list()");
        assert_eq!(prettify("find(id: i64) -> Dynamic"), "find(id: i64)");
    }

    #[test]
    fn prettify_strips_rhai_namespace_prefix() {
        assert_eq!(
            prettify("find(sku: rhai::ImmutableString) -> Dynamic"),
            "find(sku: ImmutableString)"
        );
    }

    #[test]
    fn prettify_leaves_unrelated_signatures_alone() {
        assert_eq!(prettify("foo(x: i64) -> i64"), "foo(x: i64) -> i64");
    }

    #[test]
    fn directives_block_starts_with_header_and_lists_each_directive() {
        let out = format_directives_block(Style::none(), &[]);
        assert!(out.starts_with("REPL directives:\n"));
        assert!(out.contains(":help"));
        assert!(out.contains(":quit"));
        assert!(out.contains("show available commands"));
        assert!(out.contains("exit (or Ctrl-D)"));
    }

    #[test]
    fn directives_block_aligns_description_columns() {
        let out = format_directives_block(Style::none(), &[]);
        let help_line = out.lines().find(|l| l.contains(":help")).unwrap();
        let quit_line = out.lines().find(|l| l.contains(":quit")).unwrap();
        let help_desc_col = help_line.find("show").unwrap();
        let quit_desc_col = quit_line.find("exit").unwrap();
        assert_eq!(help_desc_col, quit_desc_col);
    }

    #[test]
    fn directives_list_custom_commands_before_quit() {
        let commands = vec![
            Command {
                name: "first".into(),
                description: "first command".into(),
                callback: Box::new(|_, _| Ok(())),
            },
            Command {
                name: "second".into(),
                description: "second command".into(),
                callback: Box::new(|_, _| Ok(())),
            },
        ];
        let out = format_directives_block(Style::none(), &commands);
        assert!(out.find(":clear").unwrap() < out.find(":first").unwrap());
        assert!(out.find(":first").unwrap() < out.find(":second").unwrap());
        assert!(out.find(":second").unwrap() < out.find(":quit").unwrap());
    }

    #[test]
    fn build_help_includes_intro_when_provided() {
        let help = build_help(&[], Some("MY-APP intro"), Style::none(), &[]).unwrap();
        assert!(help.contains("MY-APP intro"));
        assert!(help.contains("REPL directives:"));
        assert!(help.contains("Available modules:"));
    }

    #[test]
    fn build_help_omits_intro_when_not_provided() {
        let help = build_help(&[], None, Style::none(), &[]).unwrap();
        assert!(help.starts_with("REPL directives:"));
    }

    #[test]
    fn build_help_lists_registered_modules() {
        let mut m = Module::new();
        rhai::FuncRegistration::new("answer")
            .with_params_info(["i64"])
            .set_into_module(&mut m, || -> Result<i64, Box<rhai::EvalAltResult>> {
                Ok(42)
            });
        let modules = vec![("ns", m)];
        let help = build_help(&modules, None, Style::none(), &[]).unwrap();
        assert!(help.contains("ns::answer"), "got: {help}");
    }

    #[test]
    fn help_lists_unique_functions_and_types_without_special_functions() {
        #[derive(Clone)]
        struct Widget(i64);

        let mut module = Module::new();
        module.set_custom_type::<Widget>("Widget");
        module.set_native_fn("find", |_: i64| Ok(1_i64));
        module.set_native_fn("find", |_: rhai::ImmutableString| Ok(2_i64));
        module.set_native_fn("make", || Ok(Widget(0)));
        module.set_native_fn("refresh", |_: &mut Widget| Ok(()));
        module.set_getter_fn("value", |value: &mut Widget| Ok(value.0));
        module.set_setter_fn("value", |value: &mut Widget, n: i64| {
            value.0 = n;
            Ok(())
        });
        module.set_indexer_get_fn(|value: &mut Widget, _: i64| Ok(value.0));
        module.set_indexer_set_fn(|value: &mut Widget, _: i64, n: i64| {
            value.0 = n;
            Ok(())
        });
        module.set_native_fn("+", |_: Widget, _: Widget| Ok(Widget(0)));
        module.set_native_fn("in", |_: Widget, _: Widget| Ok(true));
        let help = build_help(&[("items", module)], None, Style::none(), &[]).unwrap();
        let entries = help.split("Available modules:\n").nth(1).unwrap();
        assert_eq!(
            entries,
            "  type items::Widget\n  items::find\n  items::make\n  items::refresh\n"
        );
    }

    #[test]
    fn help_includes_type_only_modules_and_preserves_registration_order() {
        struct TypeOnly;
        let mut types = Module::new();
        types.set_custom_type::<TypeOnly>("TypeOnly");
        let mut functions = Module::new();
        functions.set_native_fn("run", || Ok(()));
        let help = build_help(
            &[
                ("types", types),
                ("empty", Module::new()),
                ("ops", functions),
            ],
            None,
            Style::none(),
            &[],
        )
        .unwrap();
        assert_eq!(
            help.split("Available modules:\n").nth(1).unwrap(),
            "  type types::TypeOnly\n\n  ops::run\n"
        );
    }

    #[test]
    fn help_filters_only_known_custom_mutable_receivers() {
        #[derive(Clone)]
        struct Worksheet;

        let mut module = Module::new();
        module.set_custom_type::<Worksheet>("Worksheet");
        rhai::FuncRegistration::new("name")
            .in_global_namespace()
            .with_params_info(["sheet: &mut Worksheet", "String"])
            .set_into_module(&mut module, |_: &mut Worksheet| String::new());
        rhai::FuncRegistration::new("length")
            .in_global_namespace()
            .with_params_info(["items: &mut rhai::Array", "i64"])
            .set_into_module(&mut module, |items: &mut rhai::Array| items.len() as i64);
        rhai::FuncRegistration::new("string_length")
            .in_global_namespace()
            .with_params_info(["text: &mut String", "i64"])
            .set_into_module(&mut module, |text: &mut String| text.len() as i64);
        rhai::FuncRegistration::new("unknown")
            .in_global_namespace()
            .set_into_module(&mut module, |_: &mut Worksheet| ());
        rhai::FuncRegistration::new("internal")
            .with_params_info(["sheet: &mut Worksheet", "()"])
            .set_into_module(&mut module, |_: &mut Worksheet| ());
        rhai::FuncRegistration::new("consume")
            .with_params_info(["sheet: Worksheet", "()"])
            .set_into_module(&mut module, |_: Worksheet| ());
        rhai::FuncRegistration::new("mixed")
            .in_global_namespace()
            .with_params_info(["sheet: &mut Worksheet", "()"])
            .set_into_module(&mut module, |_: &mut Worksheet| ());
        rhai::FuncRegistration::new("mixed")
            .with_params_info(["value: i64", "()"])
            .set_into_module(&mut module, |_: i64| ());

        let help = build_help(&[("sheets", module)], None, Style::none(), &[]).unwrap();
        let entries = help.split("Available modules:\n").nth(1).unwrap();
        assert_eq!(
            entries,
            "  type sheets::Worksheet\n  sheets::consume\n  sheets::internal\n  sheets::length\n  sheets::mixed\n  sheets::string_length\n  sheets::unknown\n"
        );
    }

    #[test]
    fn help_filters_exported_plugin_methods_using_generated_metadata() {
        let module = rhai::exported_module!(worksheet_plugin);
        let help = build_help(&[("sheets", module)], None, Style::none(), &[]).unwrap();
        let entries = help.split("Available modules:\n").nth(1).unwrap();
        assert_eq!(entries, "  sheets::append\n  sheets::internal_name\n");
    }

    #[test]
    fn build_works_end_to_end() {
        let builders: Vec<(&'static str, ModuleBuilder<i64>)> = vec![(
            "demo",
            Box::new(|m, state| {
                rhai::FuncRegistration::new("get")
                    .with_params_info(["i64"])
                    .set_into_module(m, move || -> Result<i64, Box<rhai::EvalAltResult>> {
                        Ok(state)
                    });
            }),
        )];

        let (engine, help, completions) = build(
            Engine::new(),
            7_i64,
            builders,
            None,
            ColorChoice::Never,
            &[],
        )
        .unwrap();
        let result: i64 = engine.eval("demo::get()").unwrap();
        assert_eq!(result, 7);
        assert!(help.contains("demo::get"));
        let (ns, sigs) = &completions.modules[0];
        assert_eq!(*ns, "demo");
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].starts_with("get("), "got: {sigs:?}");
        assert!(completions.globals.contains(&"help()".to_string()));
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

        let sigs = module_signatures(&m);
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
