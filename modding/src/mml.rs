//! MML script discovery, parsing, and engine-independent execution.
//!
//! Scripts are read only from recognized installed mods' `scripts/` folders.
//! The runtime exposes host functions explicitly so game APIs can be added
//! without giving scripts unrestricted access to the operating system.

use crate::{scan_mods, InstalledMod, ModInstallSource};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use zip::ZipArchive;

/// Maximum size of one MML file read from an installed mod.
pub const MAX_MML_SOURCE_BYTES: u64 = 1024 * 1024;
const MAX_TOKENS: usize = 100_000;
const MAX_PARSE_DEPTH: usize = 256;
const MAX_EXECUTION_STEPS: usize = 100_000;
const MAX_CALL_DEPTH: usize = 64;
const MAX_RANGE_ITEMS: usize = 10_000;
const MAX_RUNTIME_STRING_BYTES: usize = 1024 * 1024;
const MAX_RUNTIME_VALUE_BYTES: usize = 4 * 1024 * 1024;
const MAX_RUNTIME_VALUE_NODES: usize = 20_000;
const MAX_RUNTIME_VALUE_DEPTH: usize = 256;
const MAX_RUNTIME_COLLECTION_ITEMS: usize = 10_000;
const MAX_LOG_ENTRIES: usize = 2_048;
const MAX_LOG_MESSAGE_BYTES: usize = 16 * 1024;

/// A language value that may cross the boundary to a registered host function.
#[derive(Clone, Debug, PartialEq)]
pub enum MmlValue {
    Nil,
    Boolean(bool),
    Number(f64),
    String(String),
    Array(Vec<MmlValue>),
    Map(BTreeMap<String, MmlValue>),
}

impl MmlValue {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Array(_) => "array",
            Self::Map(_) => "map",
        }
    }

    fn as_number(&self) -> Result<f64, String> {
        match self {
            Self::Number(value) => Ok(*value),
            other => Err(format!("expected number, found {}", other.type_name())),
        }
    }

    fn into_runtime(self) -> RuntimeValue {
        RuntimeValue::Data(self)
    }
}

/// An installed MML source file, tagged with the owning mod and its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MmlScript {
    pub mod_id: String,
    /// Path to a folder file or a ZIP entry (`archive.zip!/scripts/file.mml`).
    pub path: String,
    pub source: String,
}

/// Scripts found in installed mods and per-entry problems that were skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptLoadReport {
    pub scripts: Vec<MmlScript>,
    pub warnings: Vec<String>,
}

/// A parse or runtime error with a mod identity and source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MmlError {
    pub mod_id: String,
    pub script_path: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for MmlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} ({}:{}:{}): {}",
            if self.mod_id.is_empty() {
                "<unknown mod>"
            } else {
                &self.mod_id
            },
            self.script_path,
            self.line,
            self.column,
            self.message
        )
    }
}

impl std::error::Error for MmlError {}

/// Read `.mml` files from valid installed mods under the supplied mods folder.
///
/// Only direct child mods accepted by `scan_mods` are considered. Folder mods
/// are read recursively below `scripts/`; ZIP mods are inspected in place and
/// never extracted. Files with invalid UTF-8 or oversized contents are skipped
/// with a warning so one bad script cannot hide other mods' scripts.
pub fn load_mod_scripts(mods_directory: &Path) -> ScriptLoadReport {
    let (mods, mut warnings) = scan_mods(mods_directory);
    let mut scripts = Vec::new();

    for installed_mod in mods {
        if !installed_mod.enabled {
            continue;
        }
        let metadata = match fs::symlink_metadata(&installed_mod.location) {
            Ok(metadata) => metadata,
            Err(error) => {
                warnings.push(format!(
                    "cannot inspect mod '{}': {error}, skipped",
                    installed_mod.location.display()
                ));
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            warnings.push(format!(
                "mod '{}' is a symbolic link, skipped",
                installed_mod.location.display()
            ));
            continue;
        }
        match installed_mod.source {
            ModInstallSource::Folder => {
                let scripts_dir = installed_mod.location.join("scripts");
                if fs::symlink_metadata(&scripts_dir)
                    .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
                {
                    let mut files = Vec::new();
                    collect_script_files(
                        &scripts_dir,
                        &scripts_dir,
                        &installed_mod.manifest.id,
                        &mut files,
                        &mut warnings,
                    );
                    files.sort();
                    for (path, relative) in files {
                        match read_script_file(&path) {
                            Ok(source) => scripts.push(MmlScript {
                                mod_id: installed_mod.manifest.id.clone(),
                                path: path.display().to_string(),
                                source,
                            }),
                            Err(error) => warnings.push(format!(
                                "'{}' in mod '{}': {error}, skipped",
                                relative, installed_mod.manifest.id
                            )),
                        }
                    }
                }
            }
            ModInstallSource::Zip => {
                read_zip_scripts(&installed_mod, &mut scripts, &mut warnings);
            }
        }
    }

    scripts.sort_by(|left, right| {
        left.mod_id
            .cmp(&right.mod_id)
            .then_with(|| left.path.cmp(&right.path))
    });
    ScriptLoadReport { scripts, warnings }
}

/// Resolve the usual per-user mods directory and read its installed scripts.
pub fn load_installed_mod_scripts() -> io::Result<ScriptLoadReport> {
    let directory = crate::mods_dir()?;
    Ok(load_mod_scripts(&directory))
}

fn collect_script_files(
    root: &Path,
    directory: &Path,
    mod_id: &str,
    files: &mut Vec<(PathBuf, String)>,
    warnings: &mut Vec<String>,
) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!(
                "cannot list scripts for mod '{mod_id}' at '{}': {error}",
                directory.display()
            ));
            return;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!(
                    "cannot read a script entry in mod '{mod_id}': {error}"
                ));
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                warnings.push(format!(
                    "cannot inspect '{}' in mod '{mod_id}': {error}",
                    entry.path().display()
                ));
                continue;
            }
        };
        // Do not follow symlinks out of a mod's declared scripts folder.
        if file_type.is_symlink() {
            continue;
        }

        let path = entry.path();
        if file_type.is_dir() {
            collect_script_files(root, &path, mod_id, files, warnings);
        } else if file_type.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("mml"))
        {
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push((path, relative));
        }
    }
}

fn read_script_file(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|error| format!("cannot read script: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_MML_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read script: {error}"))?;
    decode_script(&bytes)
}

fn decode_script(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() as u64 > MAX_MML_SOURCE_BYTES {
        return Err("script exceeds the 1 MiB size limit".to_string());
    }
    String::from_utf8(bytes.to_vec()).map_err(|error| format!("script is not valid UTF-8: {error}"))
}

fn read_zip_scripts(
    installed_mod: &InstalledMod,
    scripts: &mut Vec<MmlScript>,
    warnings: &mut Vec<String>,
) {
    let file = match fs::File::open(&installed_mod.location) {
        Ok(file) => file,
        Err(error) => {
            warnings.push(format!(
                "cannot open ZIP mod '{}': {error}",
                installed_mod.location.display()
            ));
            return;
        }
    };
    let mut archive = match ZipArchive::new(file) {
        Ok(archive) => archive,
        Err(error) => {
            warnings.push(format!(
                "cannot inspect ZIP mod '{}': {error}",
                installed_mod.location.display()
            ));
            return;
        }
    };

    let manifest_prefix = match zip_mod_prefix(&mut archive) {
        Ok(prefix) => prefix,
        Err(error) => {
            warnings.push(format!(
                "cannot locate scripts in ZIP mod '{}': {error}",
                installed_mod.location.display()
            ));
            return;
        }
    };
    let scripts_prefix = format!("{manifest_prefix}scripts/");
    let mut candidates = Vec::new();

    for index in 0..archive.len() {
        let entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!(
                    "cannot inspect ZIP entry in mod '{}': {error}",
                    installed_mod.manifest.id
                ));
                continue;
            }
        };
        let entry_name = entry.name().replace('\\', "/");
        let Some(relative) = entry_name.strip_prefix(&scripts_prefix) else {
            continue;
        };
        if entry.is_dir()
            || !safe_archive_relative_path(relative)
            || !Path::new(relative)
                .extension()
                .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("mml"))
        {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            continue;
        }
        candidates.push((index, relative.to_string()));
    }

    candidates.sort_by(|left, right| left.1.cmp(&right.1));
    for (index, relative) in candidates {
        let entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!(
                    "cannot read '{relative}' in mod '{}': {error}, skipped",
                    installed_mod.manifest.id
                ));
                continue;
            }
        };
        let mut bytes = Vec::new();
        if let Err(error) = entry.take(MAX_MML_SOURCE_BYTES + 1).read_to_end(&mut bytes) {
            warnings.push(format!(
                "cannot read '{relative}' in mod '{}': {error}, skipped",
                installed_mod.manifest.id
            ));
            continue;
        }
        match decode_script(&bytes) {
            Ok(source) => scripts.push(MmlScript {
                mod_id: installed_mod.manifest.id.clone(),
                path: format!(
                    "{}!/{scripts_prefix}{relative}",
                    installed_mod.location.display()
                ),
                source,
            }),
            Err(error) => warnings.push(format!(
                "'{relative}' in mod '{}': {error}, skipped",
                installed_mod.manifest.id
            )),
        }
    }
}

fn zip_mod_prefix(archive: &mut ZipArchive<fs::File>) -> Result<String, String> {
    let mut candidates = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("cannot inspect ZIP entry: {error}"))?;
        let name = entry.name().replace('\\', "/");
        if !entry.is_dir() && name.rsplit('/').next() == Some("moddata.xml") {
            candidates.push(name);
        }
    }
    let selected = match candidates
        .iter()
        .find(|name| name.as_str() == "moddata.xml")
    {
        Some(name) => name,
        None if candidates.len() == 1 => &candidates[0],
        None if candidates.len() > 1 => {
            return Err("multiple moddata.xml files found in ZIP".to_string())
        }
        None => return Err("moddata.xml is missing from ZIP".to_string()),
    };
    let prefix = selected
        .strip_suffix("moddata.xml")
        .expect("selected manifest has the expected file name");
    if !prefix.is_empty() && !safe_archive_relative_path(prefix.trim_end_matches('/')) {
        return Err("moddata.xml has an unsafe ZIP path".to_string());
    }
    Ok(prefix.to_string())
}

fn safe_archive_relative_path(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// A parsed MML script. Parsing is separate from execution and has no side effects.
#[derive(Clone, Debug)]
pub struct MmlProgram {
    statements: Vec<Statement>,
}

impl MmlProgram {
    /// Parse the supported MML syntax into an AST.
    pub fn parse(source: &str) -> Result<Self, MmlError> {
        if source.len() as u64 > MAX_MML_SOURCE_BYTES {
            return Err(MmlError {
                mod_id: String::new(),
                script_path: "<source>".to_string(),
                line: 1,
                column: 1,
                message: "script exceeds the 1 MiB size limit".to_string(),
            });
        }
        let tokens = Lexer::new(source)
            .tokenize()
            .map_err(|(location, message)| MmlError {
                mod_id: String::new(),
                script_path: "<source>".to_string(),
                line: location.line,
                column: location.column,
                message,
            })?;
        let statements = Parser::new(tokens)
            .parse()
            .map_err(|(location, message)| MmlError {
                mod_id: String::new(),
                script_path: "<source>".to_string(),
                line: location.line,
                column: location.column,
                message,
            })?;
        Ok(Self { statements })
    }
}

type EnvironmentRef = Rc<RefCell<Environment>>;
type HostFunction = Rc<dyn Fn(&[MmlValue]) -> Result<MmlValue, String>>;

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptLog {
    pub mod_id: String,
    pub script_path: String,
    pub line: usize,
    pub level: String,
    pub message: String,
}

/// Engine-independent interpreter for parsed MML scripts.
///
/// Host APIs are opt-in: the game registers callable functions by name, and a
/// call to an unregistered function returns a source-located error.
pub struct MmlRuntime {
    host_functions: HashMap<String, HostFunction>,
    scripts: Vec<ScriptInstance>,
    logs: Vec<ScriptLog>,
    max_execution_steps: usize,
}

impl Default for MmlRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl MmlRuntime {
    pub fn new() -> Self {
        Self {
            host_functions: HashMap::new(),
            scripts: Vec::new(),
            logs: Vec::new(),
            max_execution_steps: MAX_EXECUTION_STEPS,
        }
    }

    /// Set a per-script execution budget to stop runaway loops.
    pub fn set_max_execution_steps(&mut self, steps: usize) {
        self.max_execution_steps = steps.max(1);
    }

    /// Register a named host function, for example `vehicle.spawn`.
    pub fn register_function<F>(&mut self, name: impl Into<String>, function: F)
    where
        F: Fn(&[MmlValue]) -> Result<MmlValue, String> + 'static,
    {
        self.host_functions.insert(name.into(), Rc::new(function));
    }

    /// Parse and execute a script's top-level statements, registering its event handlers.
    pub fn execute_script(&mut self, script: &MmlScript) -> Result<(), MmlError> {
        let program = MmlProgram::parse(&script.source).map_err(|mut error| {
            error.mod_id = script.mod_id.clone();
            error.script_path = script.path.clone();
            error
        })?;
        let context = ExecutionContext {
            mod_id: script.mod_id.clone(),
            script_path: script.path.clone(),
        };
        let environment = Rc::new(RefCell::new(Environment::default()));
        let mut handlers = Vec::new();
        let mut steps_left = self.max_execution_steps;
        let mut call_depth = 0;
        match self.execute_statements(
            &program.statements,
            environment.clone(),
            &context,
            &mut handlers,
            &mut steps_left,
            &mut call_depth,
        ) {
            Ok(Flow::Normal) => {
                self.scripts.push(ScriptInstance { handlers });
                Ok(())
            }
            Ok(_) => Err(context.error(
                Location::default(),
                "control flow used outside a loop or function",
            )),
            Err((location, message)) => Err(context.error(location, message)),
        }
    }

    /// Dispatch an event to every registered handler and return all handler errors.
    pub fn dispatch_event(&mut self, name: &str, arguments: &[MmlValue]) -> Vec<MmlError> {
        let handlers: Vec<Handler> = self
            .scripts
            .iter()
            .flat_map(|script| script.handlers.iter())
            .filter(|handler| handler.name == name)
            .cloned()
            .collect();
        let mut errors = Vec::new();

        for handler in handlers {
            let context = handler.context.clone();
            if handler.parameters.len() != arguments.len() {
                errors.push(context.error(
                    handler.location,
                    format!(
                        "event '{name}' expects {} argument(s), received {}",
                        handler.parameters.len(),
                        arguments.len()
                    ),
                ));
                continue;
            }
            if let Some(message) = arguments
                .iter()
                .find_map(|argument| validate_runtime_value(argument).err())
            {
                errors.push(context.error(handler.location, message));
                continue;
            }

            let environment = Rc::new(RefCell::new(Environment {
                values: HashMap::new(),
                parent: Some(handler.environment.clone()),
            }));
            for (parameter, argument) in handler.parameters.iter().zip(arguments) {
                environment.borrow_mut().define(
                    parameter.clone(),
                    RuntimeValue::Data(argument.clone()),
                    false,
                    handler.location,
                );
            }

            let mut steps_left = self.max_execution_steps;
            let mut call_depth = 0;
            let mut nested_handlers = Vec::new();
            match self.execute_statements(
                &handler.body,
                environment,
                &context,
                &mut nested_handlers,
                &mut steps_left,
                &mut call_depth,
            ) {
                Ok(Flow::Normal | Flow::Return(_)) => {}
                Ok(_) => errors
                    .push(context.error(handler.location, "break or continue used outside a loop")),
                Err((location, message)) => errors.push(context.error(location, message)),
            }
        }

        errors
    }

    /// Read and run installed MML scripts in deterministic mod/path order.
    ///
    /// Errors are collected per script so a broken mod does not prevent other
    /// installed mods from loading.
    pub fn execute_installed(&mut self, mods_directory: &Path) -> ScriptExecutionReport {
        let loaded = load_mod_scripts(mods_directory);
        let mut errors = loaded.warnings;
        let mut executed = 0;
        for script in loaded.scripts {
            match self.execute_script(&script) {
                Ok(()) => executed += 1,
                Err(error) => errors.push(error.to_string()),
            }
        }
        ScriptExecutionReport { executed, errors }
    }

    pub fn logs(&self) -> &[ScriptLog] {
        &self.logs
    }

    pub fn take_logs(&mut self) -> Vec<ScriptLog> {
        std::mem::take(&mut self.logs)
    }

    fn execute_statements(
        &mut self,
        statements: &[Statement],
        environment: EnvironmentRef,
        context: &ExecutionContext,
        handlers: &mut Vec<Handler>,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<Flow> {
        for statement in statements {
            self.consume_step(steps_left, statement.location)?;
            let flow = self.execute_statement(
                statement,
                environment.clone(),
                context,
                handlers,
                steps_left,
                call_depth,
            )?;
            if !matches!(flow, Flow::Normal) {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn execute_statement(
        &mut self,
        statement: &Statement,
        environment: EnvironmentRef,
        context: &ExecutionContext,
        handlers: &mut Vec<Handler>,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<Flow> {
        let location = statement.location;
        match &statement.kind {
            StatementKind::Let {
                name,
                value,
                immutable,
            } => {
                let value =
                    self.evaluate(value, environment.clone(), context, steps_left, call_depth)?;
                environment
                    .borrow_mut()
                    .define(name.clone(), value, *immutable, location);
                Ok(Flow::Normal)
            }
            StatementKind::Set { target, value } => {
                let value =
                    self.evaluate(value, environment.clone(), context, steps_left, call_depth)?;
                self.assign(target, value, environment, context, steps_left, call_depth)?;
                Ok(Flow::Normal)
            }
            StatementKind::Expression(expression) => {
                self.evaluate(expression, environment, context, steps_left, call_depth)?;
                Ok(Flow::Normal)
            }
            StatementKind::Function {
                name,
                parameters,
                body,
            } => {
                let function = RuntimeValue::Function(UserFunction {
                    parameters: parameters.clone(),
                    body: body.clone(),
                    environment: environment.clone(),
                    location,
                });
                environment
                    .borrow_mut()
                    .define(name.clone(), function, true, location);
                Ok(Flow::Normal)
            }
            StatementKind::Event {
                name,
                parameters,
                body,
            } => {
                handlers.push(Handler {
                    name: name.clone(),
                    parameters: parameters.clone(),
                    body: body.clone(),
                    environment,
                    context: context.clone(),
                    location,
                });
                Ok(Flow::Normal)
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (condition, body) in branches {
                    let value = self.evaluate(
                        condition,
                        environment.clone(),
                        context,
                        steps_left,
                        call_depth,
                    )?;
                    if self.truthy(&value, condition.location)? {
                        let scoped = child_environment(environment.clone());
                        return self.execute_statements(
                            body, scoped, context, handlers, steps_left, call_depth,
                        );
                    }
                }
                if let Some(body) = otherwise {
                    return self.execute_statements(
                        body,
                        child_environment(environment),
                        context,
                        handlers,
                        steps_left,
                        call_depth,
                    );
                }
                Ok(Flow::Normal)
            }
            StatementKind::While { condition, body } => {
                loop {
                    self.consume_step(steps_left, location)?;
                    let value = self.evaluate(
                        condition,
                        environment.clone(),
                        context,
                        steps_left,
                        call_depth,
                    )?;
                    if !self.truthy(&value, condition.location)? {
                        break;
                    }
                    match self.execute_statements(
                        body,
                        child_environment(environment.clone()),
                        context,
                        handlers,
                        steps_left,
                        call_depth,
                    )? {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => break,
                        returned @ Flow::Return(_) => return Ok(returned),
                    }
                }
                Ok(Flow::Normal)
            }
            StatementKind::For {
                name,
                collection,
                body,
            } => {
                let collection = self.evaluate(
                    collection,
                    environment.clone(),
                    context,
                    steps_left,
                    call_depth,
                )?;
                let values = self.iterable_values(collection, location)?;
                for value in values {
                    self.consume_step(steps_left, location)?;
                    let scoped = child_environment(environment.clone());
                    scoped
                        .borrow_mut()
                        .define(name.clone(), value.into_runtime(), false, location);
                    match self.execute_statements(
                        body, scoped, context, handlers, steps_left, call_depth,
                    )? {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => break,
                        returned @ Flow::Return(_) => return Ok(returned),
                    }
                }
                Ok(Flow::Normal)
            }
            StatementKind::Return(value) => {
                let value = match value {
                    Some(expression) => {
                        self.evaluate(expression, environment, context, steps_left, call_depth)?
                    }
                    None => RuntimeValue::Data(MmlValue::Nil),
                };
                Ok(Flow::Return(value))
            }
            StatementKind::Break => Ok(Flow::Break),
            StatementKind::Continue => Ok(Flow::Continue),
        }
    }

    fn evaluate(
        &mut self,
        expression: &Expression,
        environment: EnvironmentRef,
        context: &ExecutionContext,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<RuntimeValue> {
        self.consume_step(steps_left, expression.location)?;
        let location = expression.location;
        let result = match &expression.kind {
            ExpressionKind::Literal(value) => Ok(RuntimeValue::Data(value.clone())),
            ExpressionKind::Variable(name) => Ok(environment
                .borrow()
                .get(name)
                .unwrap_or_else(|| RuntimeValue::Path(name.clone()))),
            ExpressionKind::Array(values) => {
                let mut result = Vec::with_capacity(values.len());
                for value in values {
                    let location = value.location;
                    let evaluated =
                        self.evaluate(value, environment.clone(), context, steps_left, call_depth)?;
                    result.push(Self::to_data(evaluated, location)?);
                }
                Ok(RuntimeValue::Data(MmlValue::Array(result)))
            }
            ExpressionKind::Map(entries) => {
                let mut result = BTreeMap::new();
                for (key, value) in entries {
                    let evaluated =
                        self.evaluate(value, environment.clone(), context, steps_left, call_depth)?;
                    result.insert(key.clone(), Self::to_data(evaluated, value.location)?);
                }
                Ok(RuntimeValue::Data(MmlValue::Map(result)))
            }
            ExpressionKind::Unary { operator, operand } => {
                let value = self.evaluate(operand, environment, context, steps_left, call_depth)?;
                match (operator.as_str(), value) {
                    ("-", RuntimeValue::Data(MmlValue::Number(value))) => {
                        Ok(RuntimeValue::Data(MmlValue::Number(-value)))
                    }
                    ("not", value) => Ok(RuntimeValue::Data(MmlValue::Boolean(
                        !self.truthy(&value, location)?,
                    ))),
                    ("-", value) => Err((
                        location,
                        format!("unary '-' requires a number, found {}", value.type_name()),
                    )),
                    _ => Err((location, format!("unknown unary operator '{operator}'"))),
                }
            }
            ExpressionKind::Binary {
                left,
                operator,
                right,
            } => {
                let left_value =
                    self.evaluate(left, environment.clone(), context, steps_left, call_depth)?;
                if operator == "and" && !self.truthy(&left_value, left.location)? {
                    return Ok(RuntimeValue::Data(MmlValue::Boolean(false)));
                }
                if operator == "or" && self.truthy(&left_value, left.location)? {
                    return Ok(RuntimeValue::Data(MmlValue::Boolean(true)));
                }
                if operator == "??" && !matches!(left_value, RuntimeValue::Data(MmlValue::Nil)) {
                    return Ok(left_value);
                }
                let right_value =
                    self.evaluate(right, environment, context, steps_left, call_depth)?;
                self.binary(&left_value, operator, &right_value, location)
                    .map(RuntimeValue::Data)
            }
            ExpressionKind::Member { object, name } => {
                let object = self.evaluate(object, environment, context, steps_left, call_depth)?;
                match object {
                    RuntimeValue::Path(path) => Ok(RuntimeValue::Path(format!("{path}.{name}"))),
                    RuntimeValue::Data(MmlValue::Map(map)) => map
                        .get(name)
                        .cloned()
                        .map(RuntimeValue::Data)
                        .ok_or_else(|| (location, format!("map has no key '{name}'"))),
                    RuntimeValue::Data(value) => Err((
                        location,
                        format!("cannot read property '{name}' from {}", value.type_name()),
                    )),
                    RuntimeValue::Function(_) => Err((
                        location,
                        "cannot read a property from a function".to_string(),
                    )),
                }
            }
            ExpressionKind::Index { object, index } => {
                let object =
                    self.evaluate(object, environment.clone(), context, steps_left, call_depth)?;
                let index = self.evaluate(index, environment, context, steps_left, call_depth)?;
                let index = Self::to_data(index, location)?;
                self.index_value(object, index, location)
            }
            ExpressionKind::Call { callee, arguments } => self.call(
                callee,
                arguments,
                environment,
                context,
                steps_left,
                call_depth,
            ),
        };
        if let Ok(RuntimeValue::Data(value)) = &result {
            validate_runtime_value(value).map_err(|message| (location, message))?;
        }
        result
    }

    fn call(
        &mut self,
        callee: &Expression,
        arguments: &[Expression],
        environment: EnvironmentRef,
        context: &ExecutionContext,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<RuntimeValue> {
        let callee_value =
            self.evaluate(callee, environment.clone(), context, steps_left, call_depth)?;
        let location = callee.location;

        if let RuntimeValue::Path(name) = callee_value {
            if name == "array.push" || name == "map.set" {
                return self.call_mutating_builtin(
                    &name,
                    arguments,
                    environment,
                    context,
                    steps_left,
                    call_depth,
                );
            }

            let mut values = Vec::with_capacity(arguments.len());
            for argument in arguments {
                let evaluated = self.evaluate(
                    argument,
                    environment.clone(),
                    context,
                    steps_left,
                    call_depth,
                )?;
                values.push(Self::to_data(evaluated, argument.location)?);
            }
            return self.call_function(
                &name,
                values,
                environment,
                context,
                location,
                steps_left,
                call_depth,
            );
        }

        let RuntimeValue::Function(function) = callee_value else {
            return Err((location, "value is not callable".to_string()));
        };
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let evaluated = self.evaluate(
                argument,
                environment.clone(),
                context,
                steps_left,
                call_depth,
            )?;
            values.push(Self::to_data(evaluated, argument.location)?);
        }
        self.call_user_function(function, values, context, steps_left, call_depth)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_function(
        &mut self,
        name: &str,
        arguments: Vec<MmlValue>,
        environment: EnvironmentRef,
        context: &ExecutionContext,
        location: Location,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<RuntimeValue> {
        if let Some(value) = self.call_builtin(name, &arguments, context, location)? {
            return Ok(RuntimeValue::Data(value));
        }
        if let Some(function) = self.host_functions.get(name) {
            return function(&arguments)
                .map(RuntimeValue::Data)
                .map_err(|error| (location, format!("host function '{name}' failed: {error}")));
        }

        if let Some(RuntimeValue::Function(function)) = environment.borrow().get(name) {
            return self.call_user_function(function, arguments, context, steps_left, call_depth);
        }
        Err((location, format!("unknown function '{name}'")))
    }

    fn call_builtin(
        &mut self,
        name: &str,
        arguments: &[MmlValue],
        context: &ExecutionContext,
        location: Location,
    ) -> EvalResult<Option<MmlValue>> {
        if let Some(level) = name.strip_prefix("log.") {
            if !matches!(level, "trace" | "debug" | "info" | "warn" | "error") {
                return Ok(None);
            }
            require_argument_count(name, arguments, 1, location)?;
            self.record_log(context, location, level, &arguments[0])?;
            return Ok(Some(MmlValue::Nil));
        }
        if name == "print" {
            require_argument_count(name, arguments, 1, location)?;
            self.record_log(context, location, "info", &arguments[0])?;
            return Ok(Some(MmlValue::Nil));
        }

        let result = match name {
            "string" => {
                require_argument_count(name, arguments, 1, location)?;
                Some(MmlValue::String(display_value(&arguments[0])))
            }
            "number" | "float" => {
                require_argument_count(name, arguments, 1, location)?;
                let number = match &arguments[0] {
                    MmlValue::Number(value) => *value,
                    MmlValue::String(text) => text
                        .parse()
                        .map_err(|_| (location, format!("cannot convert '{text}' to a number")))?,
                    other => {
                        return Err((
                            location,
                            format!("cannot convert {} to a number", other.type_name()),
                        ))
                    }
                };
                if !number.is_finite() {
                    return Err((location, "number must be finite".to_string()));
                }
                Some(MmlValue::Number(number))
            }
            "int" => {
                require_argument_count(name, arguments, 1, location)?;
                let number = match &arguments[0] {
                    MmlValue::Number(value) => *value,
                    MmlValue::String(text) => text.parse::<f64>().map_err(|_| {
                        (location, format!("cannot convert '{text}' to an integer"))
                    })?,
                    other => {
                        return Err((
                            location,
                            format!("cannot convert {} to an integer", other.type_name()),
                        ))
                    }
                };
                Some(MmlValue::Number(number.trunc()))
            }
            "type_of" => {
                require_argument_count(name, arguments, 1, location)?;
                Some(MmlValue::String(arguments[0].type_name().to_string()))
            }
            "is_nil" => {
                require_argument_count(name, arguments, 1, location)?;
                Some(MmlValue::Boolean(matches!(arguments[0], MmlValue::Nil)))
            }
            "range" => Some(range_values(arguments, location)?),
            "string.upper" | "string.lower" | "string.trim" => {
                require_argument_count(name, arguments, 1, location)?;
                let value = expect_string(&arguments[0], location)?;
                Some(MmlValue::String(match name {
                    "string.upper" => value.to_uppercase(),
                    "string.lower" => value.to_lowercase(),
                    _ => value.trim().to_string(),
                }))
            }
            "string.length" => {
                require_argument_count(name, arguments, 1, location)?;
                let value = expect_string(&arguments[0], location)?;
                Some(MmlValue::Number(value.chars().count() as f64))
            }
            "string.contains" => {
                require_argument_count(name, arguments, 2, location)?;
                Some(MmlValue::Boolean(
                    expect_string(&arguments[0], location)?
                        .contains(expect_string(&arguments[1], location)?),
                ))
            }
            "string.replace" => {
                require_argument_count(name, arguments, 3, location)?;
                let result = replace_limited(
                    expect_string(&arguments[0], location)?,
                    expect_string(&arguments[1], location)?,
                    expect_string(&arguments[2], location)?,
                    MAX_RUNTIME_STRING_BYTES,
                )
                .map_err(|error| (location, error))?;
                Some(MmlValue::String(result))
            }
            "string.substring" => {
                require_argument_count(name, arguments, 3, location)?;
                let text = expect_string(&arguments[0], location)?;
                let start = expect_nonnegative_integer(&arguments[1], location)?;
                let end = expect_nonnegative_integer(&arguments[2], location)?;
                let chars: Vec<char> = text.chars().collect();
                let start = start.min(chars.len());
                let end = end.min(chars.len()).max(start);
                Some(MmlValue::String(chars[start..end].iter().collect()))
            }
            "string.format" => {
                require_minimum_argument_count(name, arguments, 1, location)?;
                let mut formatted = expect_string(&arguments[0], location)?.to_string();
                for (index, value) in arguments.iter().enumerate().skip(1) {
                    formatted = replace_limited(
                        &formatted,
                        &format!("{{{}}}", index - 1),
                        &display_value(value),
                        MAX_RUNTIME_STRING_BYTES,
                    )
                    .map_err(|error| (location, error))?;
                }
                Some(MmlValue::String(formatted))
            }
            "math.abs" | "math.round" | "math.floor" | "math.ceil" | "math.sqrt" => {
                require_argument_count(name, arguments, 1, location)?;
                let value = arguments[0]
                    .as_number()
                    .map_err(|error| (location, error))?;
                let result = match name {
                    "math.abs" => value.abs(),
                    "math.round" => value.round(),
                    "math.floor" => value.floor(),
                    "math.ceil" => value.ceil(),
                    _ if value >= 0.0 => value.sqrt(),
                    _ => {
                        return Err((
                            location,
                            "math.sqrt requires a non-negative number".to_string(),
                        ))
                    }
                };
                Some(MmlValue::Number(result))
            }
            "math.min" | "math.max" => {
                require_minimum_argument_count(name, arguments, 1, location)?;
                let values = arguments
                    .iter()
                    .map(|value| value.as_number().map_err(|error| (location, error)))
                    .collect::<Result<Vec<_>, _>>()?;
                let result = if name == "math.min" {
                    values.into_iter().fold(f64::INFINITY, f64::min)
                } else {
                    values.into_iter().fold(f64::NEG_INFINITY, f64::max)
                };
                Some(MmlValue::Number(result))
            }
            "math.clamp" => {
                require_argument_count(name, arguments, 3, location)?;
                let value = arguments[0]
                    .as_number()
                    .map_err(|error| (location, error))?;
                let min = arguments[1]
                    .as_number()
                    .map_err(|error| (location, error))?;
                let max = arguments[2]
                    .as_number()
                    .map_err(|error| (location, error))?;
                if min > max {
                    return Err((location, "math.clamp minimum exceeds maximum".to_string()));
                }
                Some(MmlValue::Number(value.clamp(min, max)))
            }
            "math.pow" => {
                require_argument_count(name, arguments, 2, location)?;
                let base = arguments[0]
                    .as_number()
                    .map_err(|error| (location, error))?;
                let exponent = arguments[1]
                    .as_number()
                    .map_err(|error| (location, error))?;
                Some(MmlValue::Number(base.powf(exponent)))
            }
            _ => None,
        };
        Ok(result)
    }

    fn record_log(
        &mut self,
        context: &ExecutionContext,
        location: Location,
        level: &str,
        value: &MmlValue,
    ) -> EvalResult<()> {
        if self.logs.len() >= MAX_LOG_ENTRIES {
            return Err((location, "script log entry limit exceeded".to_string()));
        }
        let message = display_value(value);
        if message.len() > MAX_LOG_MESSAGE_BYTES {
            return Err((
                location,
                "script log message exceeds the 16 KiB size limit".to_string(),
            ));
        }
        self.logs.push(ScriptLog {
            mod_id: context.mod_id.clone(),
            script_path: context.script_path.clone(),
            line: location.line,
            level: level.to_string(),
            message,
        });
        Ok(())
    }

    fn call_mutating_builtin(
        &mut self,
        name: &str,
        arguments: &[Expression],
        environment: EnvironmentRef,
        context: &ExecutionContext,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<RuntimeValue> {
        let expected = if name == "array.push" { 2 } else { 3 };
        if arguments.len() != expected {
            return Err((
                arguments
                    .first()
                    .map(|argument| argument.location)
                    .unwrap_or_default(),
                format!(
                    "'{name}' expects {expected} argument(s), received {}",
                    arguments.len()
                ),
            ));
        }
        let location = arguments[0].location;
        let current = self.evaluate(
            &arguments[0],
            environment.clone(),
            context,
            steps_left,
            call_depth,
        )?;
        let current = Self::to_data(current, location)?;
        let updated = if name == "array.push" {
            let mut values = match current {
                MmlValue::Array(values) => values,
                other => {
                    return Err((
                        location,
                        format!("array.push expects an array, found {}", other.type_name()),
                    ))
                }
            };
            if values.len() >= MAX_RUNTIME_COLLECTION_ITEMS {
                return Err((location, "array exceeds the 10,000 item limit".to_string()));
            }
            let value = self.evaluate(
                &arguments[1],
                environment.clone(),
                context,
                steps_left,
                call_depth,
            )?;
            values.push(Self::to_data(value, arguments[1].location)?);
            MmlValue::Array(values)
        } else {
            let mut map = match current {
                MmlValue::Map(map) => map,
                other => {
                    return Err((
                        location,
                        format!("map.set expects a map, found {}", other.type_name()),
                    ))
                }
            };
            let key = self.evaluate(
                &arguments[1],
                environment.clone(),
                context,
                steps_left,
                call_depth,
            )?;
            let key = Self::to_data(key, arguments[1].location)?;
            let MmlValue::String(key) = key else {
                return Err((
                    arguments[1].location,
                    "map.set key must be a string".to_string(),
                ));
            };
            if !map.contains_key(&key) && map.len() >= MAX_RUNTIME_COLLECTION_ITEMS {
                return Err((location, "map exceeds the 10,000 item limit".to_string()));
            }
            let value = self.evaluate(
                &arguments[2],
                environment.clone(),
                context,
                steps_left,
                call_depth,
            )?;
            let value = Self::to_data(value, arguments[2].location)?;
            map.insert(key, value);
            MmlValue::Map(map)
        };
        validate_runtime_value(&updated).map_err(|error| (location, error))?;
        self.assign(
            &arguments[0],
            RuntimeValue::Data(updated),
            environment,
            context,
            steps_left,
            call_depth,
        )?;
        Ok(RuntimeValue::Data(MmlValue::Nil))
    }

    fn call_user_function(
        &mut self,
        function: UserFunction,
        arguments: Vec<MmlValue>,
        context: &ExecutionContext,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<RuntimeValue> {
        if function.parameters.len() != arguments.len() {
            return Err((
                function.location,
                format!(
                    "function expects {} argument(s), received {}",
                    function.parameters.len(),
                    arguments.len()
                ),
            ));
        }
        if *call_depth >= MAX_CALL_DEPTH {
            return Err((
                function.location,
                "maximum function call depth exceeded".to_string(),
            ));
        }
        *call_depth += 1;
        let environment = child_environment(function.environment);
        for (parameter, value) in function.parameters.into_iter().zip(arguments) {
            environment.borrow_mut().define(
                parameter,
                RuntimeValue::Data(value),
                false,
                function.location,
            );
        }
        let mut handlers = Vec::new();
        let result = self.execute_statements(
            &function.body,
            environment,
            context,
            &mut handlers,
            steps_left,
            call_depth,
        );
        *call_depth -= 1;
        match result? {
            Flow::Normal => Ok(RuntimeValue::Data(MmlValue::Nil)),
            Flow::Return(value) => Ok(value),
            Flow::Break | Flow::Continue => Err((
                function.location,
                "break or continue used outside a loop".to_string(),
            )),
        }
    }

    fn assign(
        &mut self,
        target: &Expression,
        value: RuntimeValue,
        environment: EnvironmentRef,
        context: &ExecutionContext,
        steps_left: &mut usize,
        call_depth: &mut usize,
    ) -> EvalResult<()> {
        match &target.kind {
            ExpressionKind::Variable(name) => environment
                .borrow_mut()
                .assign(name, value, target.location)
                .map_err(|error| (target.location, error)),
            ExpressionKind::Member { object, name } => {
                let evaluated =
                    self.evaluate(object, environment.clone(), context, steps_left, call_depth)?;
                let mut object_value = Self::to_data(evaluated, object.location)?;
                let MmlValue::Map(ref mut map) = object_value else {
                    return Err((
                        target.location,
                        "properties can only be assigned on maps".to_string(),
                    ));
                };
                map.insert(name.clone(), Self::to_data(value, target.location)?);
                validate_runtime_value(&object_value)
                    .map_err(|message| (target.location, message))?;
                self.assign(
                    object,
                    RuntimeValue::Data(object_value),
                    environment,
                    context,
                    steps_left,
                    call_depth,
                )
            }
            ExpressionKind::Index { object, index } => {
                let evaluated =
                    self.evaluate(object, environment.clone(), context, steps_left, call_depth)?;
                let mut object_value = Self::to_data(evaluated, object.location)?;
                let evaluated =
                    self.evaluate(index, environment.clone(), context, steps_left, call_depth)?;
                let index_value = Self::to_data(evaluated, index.location)?;
                match (&mut object_value, index_value) {
                    (MmlValue::Array(values), MmlValue::Number(index)) => {
                        let index = checked_index(index, values.len(), target.location)?;
                        values[index] = Self::to_data(value, target.location)?;
                    }
                    (MmlValue::Map(map), MmlValue::String(key)) => {
                        map.insert(key, Self::to_data(value, target.location)?);
                    }
                    (container, other) => {
                        return Err((
                            target.location,
                            format!(
                                "cannot assign {} index on {}",
                                other.type_name(),
                                container.type_name()
                            ),
                        ))
                    }
                }
                validate_runtime_value(&object_value)
                    .map_err(|message| (target.location, message))?;
                self.assign(
                    object,
                    RuntimeValue::Data(object_value),
                    environment,
                    context,
                    steps_left,
                    call_depth,
                )
            }
            _ => Err((
                target.location,
                "assignment target must be a variable, property, or index".to_string(),
            )),
        }
    }

    fn binary(
        &self,
        left: &RuntimeValue,
        operator: &str,
        right: &RuntimeValue,
        location: Location,
    ) -> EvalResult<MmlValue> {
        let left = Self::to_data(left.clone(), location)?;
        let right = Self::to_data(right.clone(), location)?;
        let result = match operator {
            "==" => MmlValue::Boolean(left == right),
            "!=" => MmlValue::Boolean(left != right),
            "and" => MmlValue::Boolean(
                self.truthy(&left.into_runtime(), location)?
                    && self.truthy(&right.into_runtime(), location)?,
            ),
            "or" => MmlValue::Boolean(
                self.truthy(&left.into_runtime(), location)?
                    || self.truthy(&right.into_runtime(), location)?,
            ),
            "??" => {
                if matches!(left, MmlValue::Nil) {
                    right
                } else {
                    left
                }
            }
            "+" => match (left, right) {
                (MmlValue::Number(a), MmlValue::Number(b)) => MmlValue::Number(a + b),
                (MmlValue::String(mut a), MmlValue::String(b)) => {
                    if a.len().saturating_add(b.len()) > MAX_RUNTIME_STRING_BYTES {
                        return Err((
                            location,
                            "string value exceeds the 1 MiB size limit".to_string(),
                        ));
                    }
                    a.push_str(&b);
                    MmlValue::String(a)
                }
                (a, b) => {
                    return Err((
                        location,
                        format!(
                            "'+' requires two numbers or two strings, found {} and {}",
                            a.type_name(),
                            b.type_name()
                        ),
                    ))
                }
            },
            "-" | "*" | "/" | "%" | ">" | ">=" | "<" | "<=" => {
                let (a, b) =
                    if operator == ">" || operator == ">=" || operator == "<" || operator == "<=" {
                        match (&left, &right) {
                            (MmlValue::String(a), MmlValue::String(b)) => {
                                return Ok(MmlValue::Boolean(match operator {
                                    ">" => a > b,
                                    ">=" => a >= b,
                                    "<" => a < b,
                                    _ => a <= b,
                                }))
                            }
                            _ => (
                                left.as_number().map_err(|error| (location, error))?,
                                right.as_number().map_err(|error| (location, error))?,
                            ),
                        }
                    } else {
                        (
                            left.as_number().map_err(|error| (location, error))?,
                            right.as_number().map_err(|error| (location, error))?,
                        )
                    };
                match operator {
                    "-" => MmlValue::Number(a - b),
                    "*" => MmlValue::Number(a * b),
                    "/" if b != 0.0 => MmlValue::Number(a / b),
                    "/" => return Err((location, "division by zero".to_string())),
                    "%" if b != 0.0 => MmlValue::Number(a % b),
                    "%" => return Err((location, "remainder by zero".to_string())),
                    ">" => MmlValue::Boolean(a > b),
                    ">=" => MmlValue::Boolean(a >= b),
                    "<" => MmlValue::Boolean(a < b),
                    _ => MmlValue::Boolean(a <= b),
                }
            }
            _ => return Err((location, format!("unknown binary operator '{operator}'"))),
        };
        if let MmlValue::Number(value) = result {
            if !value.is_finite() {
                return Err((
                    location,
                    "numeric operation produced a non-finite result".to_string(),
                ));
            }
            Ok(MmlValue::Number(value))
        } else {
            Ok(result)
        }
    }

    fn index_value(
        &self,
        object: RuntimeValue,
        index: MmlValue,
        location: Location,
    ) -> EvalResult<RuntimeValue> {
        let object = Self::to_data(object, location)?;
        let value = match (object, index) {
            (MmlValue::Array(values), MmlValue::Number(index)) => values
                .get(checked_index(index, values.len(), location)?)
                .cloned(),
            (MmlValue::String(value), MmlValue::Number(index)) => {
                let values: Vec<char> = value.chars().collect();
                values
                    .get(checked_index(index, values.len(), location)?)
                    .map(|character| MmlValue::String(character.to_string()))
            }
            (MmlValue::Map(values), MmlValue::String(key)) => values.get(&key).cloned(),
            (object, index) => {
                return Err((
                    location,
                    format!(
                        "cannot index {} with {}",
                        object.type_name(),
                        index.type_name()
                    ),
                ))
            }
        };
        value
            .map(RuntimeValue::Data)
            .ok_or_else(|| (location, "index or map key does not exist".to_string()))
    }

    fn iterable_values(
        &self,
        value: RuntimeValue,
        location: Location,
    ) -> EvalResult<Vec<MmlValue>> {
        match Self::to_data(value, location)? {
            MmlValue::Array(values) => Ok(values),
            MmlValue::String(value) => Ok(value
                .chars()
                .map(|character| MmlValue::String(character.to_string()))
                .collect()),
            MmlValue::Map(values) => Ok(values.into_keys().map(MmlValue::String).collect()),
            other => Err((
                location,
                format!("{} cannot be iterated", other.type_name()),
            )),
        }
    }

    fn truthy(&self, value: &RuntimeValue, location: Location) -> EvalResult<bool> {
        match value {
            RuntimeValue::Data(MmlValue::Boolean(value)) => Ok(*value),
            RuntimeValue::Data(MmlValue::Nil) => Ok(false),
            RuntimeValue::Data(MmlValue::Number(value)) => Ok(*value != 0.0),
            RuntimeValue::Data(MmlValue::String(value)) => Ok(!value.is_empty()),
            RuntimeValue::Data(_) => Ok(true),
            RuntimeValue::Path(path) => Err((location, format!("unknown variable '{path}'"))),
            RuntimeValue::Function(_) => Ok(true),
        }
    }

    fn to_data(value: RuntimeValue, location: Location) -> EvalResult<MmlValue> {
        match value {
            RuntimeValue::Data(value) => Ok(value),
            RuntimeValue::Path(path) => Err((location, format!("unknown variable '{path}'"))),
            RuntimeValue::Function(_) => Err((
                location,
                "function values cannot be used as data".to_string(),
            )),
        }
    }

    fn consume_step(&self, steps_left: &mut usize, location: Location) -> EvalResult<()> {
        if *steps_left == 0 {
            return Err((location, "script execution step limit exceeded".to_string()));
        }
        *steps_left -= 1;
        Ok(())
    }
}

/// Result of executing all scripts discovered in a mods folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptExecutionReport {
    pub executed: usize,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug)]
enum RuntimeValue {
    Data(MmlValue),
    Path(String),
    Function(UserFunction),
}

impl RuntimeValue {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Data(value) => value.type_name(),
            Self::Path(_) => "unresolved name",
            Self::Function(_) => "function",
        }
    }
}

#[derive(Clone, Debug)]
struct UserFunction {
    parameters: Vec<String>,
    body: Vec<Statement>,
    environment: EnvironmentRef,
    location: Location,
}

#[derive(Clone, Debug)]
struct Handler {
    name: String,
    parameters: Vec<String>,
    body: Vec<Statement>,
    environment: EnvironmentRef,
    context: ExecutionContext,
    location: Location,
}

#[derive(Clone, Debug, Default)]
struct ScriptInstance {
    handlers: Vec<Handler>,
}

#[derive(Clone, Debug, Default)]
struct Environment {
    values: HashMap<String, Binding>,
    parent: Option<EnvironmentRef>,
}

#[derive(Clone, Debug)]
struct Binding {
    value: RuntimeValue,
    immutable: bool,
}

impl Environment {
    fn define(&mut self, name: String, value: RuntimeValue, immutable: bool, _location: Location) {
        self.values.insert(name, Binding { value, immutable });
    }

    fn get(&self, name: &str) -> Option<RuntimeValue> {
        self.values
            .get(name)
            .map(|binding| binding.value.clone())
            .or_else(|| {
                self.parent
                    .as_ref()
                    .and_then(|parent| parent.borrow().get(name))
            })
    }

    fn assign(
        &mut self,
        name: &str,
        value: RuntimeValue,
        _location: Location,
    ) -> Result<(), String> {
        if let Some(binding) = self.values.get_mut(name) {
            if binding.immutable {
                return Err(format!("cannot assign to constant '{name}'"));
            }
            binding.value = value;
            return Ok(());
        }
        let Some(parent) = self.parent.clone() else {
            return Err(format!("unknown variable '{name}'"));
        };
        let result = parent.borrow_mut().assign(name, value, _location);
        result
    }
}

fn child_environment(parent: EnvironmentRef) -> EnvironmentRef {
    Rc::new(RefCell::new(Environment {
        values: HashMap::new(),
        parent: Some(parent),
    }))
}

#[derive(Clone, Debug)]
struct ExecutionContext {
    mod_id: String,
    script_path: String,
}

impl ExecutionContext {
    fn error(&self, location: Location, message: impl Into<String>) -> MmlError {
        MmlError {
            mod_id: self.mod_id.clone(),
            script_path: self.script_path.clone(),
            line: location.line,
            column: location.column,
            message: message.into(),
        }
    }
}

type EvalResult<T> = Result<T, (Location, String)>;

fn display_value(value: &MmlValue) -> String {
    match value {
        MmlValue::Nil => "nil".to_string(),
        MmlValue::Boolean(value) => value.to_string(),
        MmlValue::Number(value) if value.fract() == 0.0 => format!("{value:.0}"),
        MmlValue::Number(value) => value.to_string(),
        MmlValue::String(value) => value.clone(),
        MmlValue::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(display_value)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        MmlValue::Map(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!("{key}: {}", display_value(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn validate_runtime_value(root: &MmlValue) -> Result<(), String> {
    let mut pending = vec![(root, 0usize)];
    let mut total_bytes = 0usize;
    let mut total_nodes = 0usize;
    while let Some((value, depth)) = pending.pop() {
        total_nodes += 1;
        if total_nodes > MAX_RUNTIME_VALUE_NODES {
            return Err(format!(
                "value exceeds the {MAX_RUNTIME_VALUE_NODES} item limit"
            ));
        }
        if depth > MAX_RUNTIME_VALUE_DEPTH {
            return Err("value exceeds the maximum nesting depth".to_string());
        }
        let value_bytes = match value {
            MmlValue::Nil => 1,
            MmlValue::Boolean(_) => 1,
            MmlValue::Number(number) => {
                if !number.is_finite() {
                    return Err("numbers must be finite".to_string());
                }
                std::mem::size_of::<f64>()
            }
            MmlValue::String(text) => {
                if text.len() > MAX_RUNTIME_STRING_BYTES {
                    return Err("string value exceeds the 1 MiB size limit".to_string());
                }
                text.len()
            }
            MmlValue::Array(values) => {
                if values.len() > MAX_RUNTIME_COLLECTION_ITEMS {
                    return Err("array exceeds the 10,000 item limit".to_string());
                }
                pending.extend(values.iter().map(|value| (value, depth + 1)));
                values.len() * std::mem::size_of::<usize>()
            }
            MmlValue::Map(values) => {
                if values.len() > MAX_RUNTIME_COLLECTION_ITEMS {
                    return Err("map exceeds the 10,000 item limit".to_string());
                }
                for (key, value) in values {
                    if key.len() > MAX_RUNTIME_STRING_BYTES {
                        return Err("map key exceeds the 1 MiB size limit".to_string());
                    }
                    total_bytes = total_bytes.saturating_add(key.len());
                    pending.push((value, depth + 1));
                }
                values.len() * (std::mem::size_of::<usize>() * 2)
            }
        };
        total_bytes = total_bytes.saturating_add(value_bytes);
        if total_bytes > MAX_RUNTIME_VALUE_BYTES {
            return Err("value exceeds the 4 MiB size limit".to_string());
        }
    }
    Ok(())
}

fn replace_limited(
    text: &str,
    pattern: &str,
    replacement: &str,
    maximum_bytes: usize,
) -> Result<String, String> {
    let matches = text.matches(pattern).count();
    let removed = matches
        .checked_mul(pattern.len())
        .ok_or_else(|| "replacement output size overflowed".to_string())?;
    let retained = text
        .len()
        .checked_sub(removed)
        .ok_or_else(|| "replacement output size overflowed".to_string())?;
    let inserted = matches
        .checked_mul(replacement.len())
        .ok_or_else(|| "replacement output size overflowed".to_string())?;
    let output_size = retained
        .checked_add(inserted)
        .ok_or_else(|| "replacement output size overflowed".to_string())?;
    if output_size > maximum_bytes {
        return Err(format!(
            "replacement output exceeds the {} byte size limit",
            maximum_bytes
        ));
    }
    Ok(text.replace(pattern, replacement))
}

fn require_argument_count(
    name: &str,
    arguments: &[MmlValue],
    expected: usize,
    location: Location,
) -> EvalResult<()> {
    if arguments.len() == expected {
        Ok(())
    } else {
        Err((
            location,
            format!(
                "'{name}' expects {expected} argument(s), received {}",
                arguments.len()
            ),
        ))
    }
}

fn require_minimum_argument_count(
    name: &str,
    arguments: &[MmlValue],
    minimum: usize,
    location: Location,
) -> EvalResult<()> {
    if arguments.len() >= minimum {
        Ok(())
    } else {
        Err((
            location,
            format!(
                "'{name}' expects at least {minimum} argument(s), received {}",
                arguments.len()
            ),
        ))
    }
}

fn expect_string(value: &MmlValue, location: Location) -> EvalResult<&str> {
    match value {
        MmlValue::String(value) => Ok(value),
        other => Err((
            location,
            format!("expected string, found {}", other.type_name()),
        )),
    }
}

fn expect_nonnegative_integer(value: &MmlValue, location: Location) -> EvalResult<usize> {
    match value {
        MmlValue::Number(value) if value.is_finite() && *value >= 0.0 && value.fract() == 0.0 => {
            Ok((*value).min(usize::MAX as f64) as usize)
        }
        _ => Err((location, "expected a non-negative integer".to_string())),
    }
}

fn checked_index(index: f64, len: usize, location: Location) -> EvalResult<usize> {
    if !index.is_finite() || index.fract() != 0.0 || index < 0.0 || index >= len as f64 {
        return Err((location, format!("index {index} is out of bounds")));
    }
    Ok(index as usize)
}

fn range_values(arguments: &[MmlValue], location: Location) -> EvalResult<MmlValue> {
    if !(1..=2).contains(&arguments.len()) {
        return Err((
            location,
            format!(
                "'range' expects one or two arguments, received {}",
                arguments.len()
            ),
        ));
    }
    let (start, end) = if arguments.len() == 1 {
        (
            0.0,
            arguments[0]
                .as_number()
                .map_err(|error| (location, error))?,
        )
    } else {
        (
            arguments[0]
                .as_number()
                .map_err(|error| (location, error))?,
            arguments[1]
                .as_number()
                .map_err(|error| (location, error))?,
        )
    };
    if !start.is_finite() || !end.is_finite() || start.fract() != 0.0 || end.fract() != 0.0 {
        return Err((location, "range bounds must be finite integers".to_string()));
    }
    let count = (end - start).max(0.0);
    if count > MAX_RANGE_ITEMS as f64 {
        return Err((
            location,
            format!("range exceeds the {MAX_RANGE_ITEMS} item limit"),
        ));
    }
    Ok(MmlValue::Array(
        (0..count as usize)
            .map(|offset| MmlValue::Number(start + offset as f64))
            .collect(),
    ))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Location {
    line: usize,
    column: usize,
}

#[derive(Clone, Debug, PartialEq)]
enum TokenKind {
    Identifier(String),
    Number(f64),
    String(String),
    Symbol(String),
    Newline,
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    location: Location,
}

struct Lexer<'a> {
    source: &'a str,
    offset: usize,
    line: usize,
    column: usize,
    tokens: Vec<Token>,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            offset: 0,
            line: 1,
            column: 1,
            tokens: Vec::new(),
        }
    }

    fn tokenize(mut self) -> Result<Vec<Token>, (Location, String)> {
        while let Some(character) = self.peek() {
            let location = self.location();
            match character {
                ' ' | '\t' | '\r' => {
                    self.advance();
                }
                '\n' => {
                    self.advance();
                    self.push(TokenKind::Newline, location)?;
                }
                '#' => {
                    while self.peek().is_some_and(|value| value != '\n') {
                        self.advance();
                    }
                }
                '"' => self.read_string(location)?,
                '0'..='9' => self.read_number(location)?,
                'a'..='z' | 'A'..='Z' | '_' => self.read_identifier(location)?,
                _ => self.read_symbol(location)?,
            }
        }
        self.push(TokenKind::Eof, self.location())?;
        Ok(self.tokens)
    }

    fn read_string(&mut self, location: Location) -> Result<(), (Location, String)> {
        self.advance();
        let mut value = String::new();
        loop {
            match self.advance() {
                Some('"') => break,
                Some('\\') => match self.advance() {
                    Some('"') => value.push('"'),
                    Some('\\') => value.push('\\'),
                    Some('n') => value.push('\n'),
                    Some('r') => value.push('\r'),
                    Some('t') => value.push('\t'),
                    Some(other) => {
                        return Err((
                            self.location(),
                            format!("unknown string escape '\\{other}'"),
                        ))
                    }
                    None => return Err((location, "unterminated string escape".to_string())),
                },
                Some('\n') | None => return Err((location, "unterminated string".to_string())),
                Some(character) => value.push(character),
            }
        }
        self.push(TokenKind::String(value), location)
    }

    fn read_number(&mut self, location: Location) -> Result<(), (Location, String)> {
        let start = self.offset;
        while self.peek().is_some_and(|value| value.is_ascii_digit()) {
            self.advance();
        }
        if self.peek() == Some('.') && self.peek_next().is_some_and(|value| value.is_ascii_digit())
        {
            self.advance();
            while self.peek().is_some_and(|value| value.is_ascii_digit()) {
                self.advance();
            }
        }
        if self
            .peek()
            .is_some_and(|value| value == 'e' || value == 'E')
        {
            self.advance();
            if self
                .peek()
                .is_some_and(|value| value == '+' || value == '-')
            {
                self.advance();
            }
            let exponent_start = self.offset;
            while self.peek().is_some_and(|value| value.is_ascii_digit()) {
                self.advance();
            }
            if exponent_start == self.offset {
                return Err((location, "number exponent requires digits".to_string()));
            }
        }
        let text = &self.source[start..self.offset];
        let value = text
            .parse::<f64>()
            .map_err(|_| (location, format!("invalid number '{text}'")))?;
        if !value.is_finite() {
            return Err((location, "number must be finite".to_string()));
        }
        self.push(TokenKind::Number(value), location)
    }

    fn read_identifier(&mut self, location: Location) -> Result<(), (Location, String)> {
        let start = self.offset;
        while self
            .peek()
            .is_some_and(|value| value.is_ascii_alphanumeric() || value == '_')
        {
            self.advance();
        }
        self.push(
            TokenKind::Identifier(self.source[start..self.offset].to_string()),
            location,
        )
    }

    fn read_symbol(&mut self, location: Location) -> Result<(), (Location, String)> {
        let first = self.advance().expect("peek returned a character");
        let second = self.peek();
        let symbol = match (first, second) {
            ('=', Some('=')) | ('!', Some('=')) | ('<', Some('=')) | ('>', Some('=')) => {
                self.advance();
                format!("{first}=")
            }
            ('?', Some('?')) => {
                self.advance();
                "??".to_string()
            }
            (
                value @ ('{' | '}' | '(' | ')' | '[' | ']' | ',' | ':' | '.' | ';' | '+' | '-'
                | '*' | '/' | '%' | '=' | '<' | '>'),
                _,
            ) => value.to_string(),
            _ => return Err((location, format!("unexpected character '{first}'"))),
        };
        self.push(TokenKind::Symbol(symbol), location)
    }

    fn push(&mut self, kind: TokenKind, location: Location) -> Result<(), (Location, String)> {
        if self.tokens.len() >= MAX_TOKENS {
            return Err((
                location,
                format!("script exceeds the {MAX_TOKENS} token limit"),
            ));
        }
        self.tokens.push(Token { kind, location });
        Ok(())
    }

    fn peek(&self) -> Option<char> {
        self.source[self.offset..].chars().next()
    }

    fn peek_next(&self) -> Option<char> {
        self.source[self.offset..].chars().nth(1)
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.offset += character.len_utf8();
        if character == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(character)
    }

    fn location(&self) -> Location {
        Location {
            line: self.line,
            column: self.column,
        }
    }
}

#[derive(Clone, Debug)]
struct Statement {
    kind: StatementKind,
    location: Location,
}

#[derive(Clone, Debug)]
enum StatementKind {
    Let {
        name: String,
        value: Expression,
        immutable: bool,
    },
    Set {
        target: Expression,
        value: Expression,
    },
    Expression(Expression),
    Function {
        name: String,
        parameters: Vec<String>,
        body: Vec<Statement>,
    },
    Event {
        name: String,
        parameters: Vec<String>,
        body: Vec<Statement>,
    },
    If {
        branches: Vec<(Expression, Vec<Statement>)>,
        otherwise: Option<Vec<Statement>>,
    },
    While {
        condition: Expression,
        body: Vec<Statement>,
    },
    For {
        name: String,
        collection: Expression,
        body: Vec<Statement>,
    },
    Return(Option<Expression>),
    Break,
    Continue,
}

#[derive(Clone, Debug)]
struct Expression {
    kind: ExpressionKind,
    location: Location,
}

#[derive(Clone, Debug)]
enum ExpressionKind {
    Literal(MmlValue),
    Variable(String),
    Array(Vec<Expression>),
    Map(Vec<(String, Expression)>),
    Unary {
        operator: String,
        operand: Box<Expression>,
    },
    Binary {
        left: Box<Expression>,
        operator: String,
        right: Box<Expression>,
    },
    Member {
        object: Box<Expression>,
        name: String,
    },
    Index {
        object: Box<Expression>,
        index: Box<Expression>,
    },
    Call {
        callee: Box<Expression>,
        arguments: Vec<Expression>,
    },
}

#[derive(Clone, Debug)]
enum Flow {
    Normal,
    Return(RuntimeValue),
    Break,
    Continue,
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    nesting: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            index: 0,
            nesting: 0,
        }
    }

    fn parse(mut self) -> Result<Vec<Statement>, (Location, String)> {
        let mut statements = Vec::new();
        self.skip_separators();
        while !self.at_eof() {
            statements.push(self.parse_statement()?);
            self.require_statement_end()?;
            self.skip_separators();
        }
        Ok(statements)
    }

    fn parse_statement(&mut self) -> Result<Statement, (Location, String)> {
        let location = self.current().location;
        if self.take_keyword("let") || self.take_keyword("const") {
            let immutable = self.previous_keyword("const");
            let name = self.expect_identifier("expected a variable name")?;
            self.expect_symbol("=", "expected '=' after variable name")?;
            let value = self.parse_expression(0)?;
            return Ok(Statement {
                kind: StatementKind::Let {
                    name,
                    value,
                    immutable,
                },
                location,
            });
        }
        if self.take_keyword("set") {
            let target = self.parse_expression(0)?;
            if !matches!(
                target.kind,
                ExpressionKind::Variable(_)
                    | ExpressionKind::Member { .. }
                    | ExpressionKind::Index { .. }
            ) {
                return Err((target.location, "invalid assignment target".to_string()));
            }
            self.expect_symbol("=", "expected '=' in assignment")?;
            let value = self.parse_expression(0)?;
            return Ok(Statement {
                kind: StatementKind::Set { target, value },
                location,
            });
        }
        if self.take_keyword("function") {
            let name = self.expect_identifier("expected a function name")?;
            let (parameters, body) = self.parse_function_tail()?;
            return Ok(Statement {
                kind: StatementKind::Function {
                    name,
                    parameters,
                    body,
                },
                location,
            });
        }
        if self.take_keyword("on") {
            let name = self.parse_event_name()?;
            let parameters = if self.take_symbol("(") {
                self.parse_parameters_after_open()?
            } else {
                Vec::new()
            };
            let body = self.parse_block()?;
            return Ok(Statement {
                kind: StatementKind::Event {
                    name,
                    parameters,
                    body,
                },
                location,
            });
        }
        if self.take_keyword("if") {
            let condition = self.parse_expression(0)?;
            let body = self.parse_block()?;
            let mut branches = vec![(condition, body)];
            let mut otherwise = None;
            while self.take_keyword("else") {
                if self.take_keyword("if") {
                    let condition = self.parse_expression(0)?;
                    branches.push((condition, self.parse_block()?));
                } else {
                    otherwise = Some(self.parse_block()?);
                    break;
                }
            }
            return Ok(Statement {
                kind: StatementKind::If {
                    branches,
                    otherwise,
                },
                location,
            });
        }
        if self.take_keyword("while") {
            let condition = self.parse_expression(0)?;
            let body = self.parse_block()?;
            return Ok(Statement {
                kind: StatementKind::While { condition, body },
                location,
            });
        }
        if self.take_keyword("for") {
            let name = self.expect_identifier("expected a loop variable")?;
            if !self.take_keyword("in") {
                return Err((
                    self.current().location,
                    "expected 'in' after loop variable".to_string(),
                ));
            }
            let collection = self.parse_expression(0)?;
            let body = self.parse_block()?;
            return Ok(Statement {
                kind: StatementKind::For {
                    name,
                    collection,
                    body,
                },
                location,
            });
        }
        if self.take_keyword("return") {
            let value = if self.at_statement_end() {
                None
            } else {
                Some(self.parse_expression(0)?)
            };
            return Ok(Statement {
                kind: StatementKind::Return(value),
                location,
            });
        }
        if self.take_keyword("break") {
            return Ok(Statement {
                kind: StatementKind::Break,
                location,
            });
        }
        if self.take_keyword("continue") {
            return Ok(Statement {
                kind: StatementKind::Continue,
                location,
            });
        }

        Ok(Statement {
            kind: StatementKind::Expression(self.parse_expression(0)?),
            location,
        })
    }

    fn parse_expression(
        &mut self,
        minimum_precedence: u8,
    ) -> Result<Expression, (Location, String)> {
        self.enter_nesting()?;
        let result = self.parse_expression_inner(minimum_precedence);
        self.nesting -= 1;
        result
    }

    fn parse_expression_inner(
        &mut self,
        minimum_precedence: u8,
    ) -> Result<Expression, (Location, String)> {
        let mut left = self.parse_unary()?;
        let mut chain_depth = 0;
        while let Some(operator) = self.current_symbol_or_keyword() {
            let Some((precedence, right_associative)) = binary_precedence(&operator) else {
                break;
            };
            if precedence < minimum_precedence {
                break;
            }
            let location = self.current().location;
            self.advance();
            chain_depth += 1;
            if chain_depth > MAX_PARSE_DEPTH {
                return Err((
                    location,
                    "maximum expression chain depth exceeded".to_string(),
                ));
            }
            let next_minimum = if right_associative {
                precedence
            } else {
                precedence + 1
            };
            let right = self.parse_expression(next_minimum)?;
            left = Expression {
                kind: ExpressionKind::Binary {
                    left: Box::new(left),
                    operator,
                    right: Box::new(right),
                },
                location,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expression, (Location, String)> {
        if self.take_symbol("-") || self.take_keyword("not") {
            let token = self.previous().clone();
            let operator = match token.kind {
                TokenKind::Symbol(value) | TokenKind::Identifier(value) => value,
                _ => unreachable!(),
            };
            self.enter_nesting()?;
            let operand = self.parse_unary();
            self.nesting -= 1;
            return Ok(Expression {
                kind: ExpressionKind::Unary {
                    operator,
                    operand: Box::new(operand?),
                },
                location: token.location,
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expression, (Location, String)> {
        let mut expression = self.parse_primary()?;
        let mut chain_depth = 0;
        loop {
            if !self.check_symbol(".") && !self.check_symbol("(") && !self.check_symbol("[") {
                break;
            }
            chain_depth += 1;
            if chain_depth > MAX_PARSE_DEPTH {
                return Err((
                    self.current().location,
                    "maximum expression chain depth exceeded".to_string(),
                ));
            }
            if self.take_symbol(".") {
                let name = self.expect_identifier("expected a property name after '.'")?;
                expression = Expression {
                    location: expression.location,
                    kind: ExpressionKind::Member {
                        object: Box::new(expression),
                        name,
                    },
                };
            } else if self.take_symbol("(") {
                let arguments = self.parse_arguments_after_open()?;
                expression = Expression {
                    location: expression.location,
                    kind: ExpressionKind::Call {
                        callee: Box::new(expression),
                        arguments,
                    },
                };
            } else if self.take_symbol("[") {
                let index = self.parse_expression(0)?;
                self.expect_symbol("]", "expected ']' after index")?;
                expression = Expression {
                    location: expression.location,
                    kind: ExpressionKind::Index {
                        object: Box::new(expression),
                        index: Box::new(index),
                    },
                };
            } else {
                break;
            }
        }
        Ok(expression)
    }

    fn parse_primary(&mut self) -> Result<Expression, (Location, String)> {
        let token = self.current().clone();
        match token.kind {
            TokenKind::Number(value) => {
                self.advance();
                Ok(Expression {
                    kind: ExpressionKind::Literal(MmlValue::Number(value)),
                    location: token.location,
                })
            }
            TokenKind::String(value) => {
                self.advance();
                Ok(Expression {
                    kind: ExpressionKind::Literal(MmlValue::String(value)),
                    location: token.location,
                })
            }
            TokenKind::Identifier(value) => {
                self.advance();
                let literal = match value.as_str() {
                    "true" => Some(MmlValue::Boolean(true)),
                    "false" => Some(MmlValue::Boolean(false)),
                    "nil" => Some(MmlValue::Nil),
                    _ => None,
                };
                Ok(Expression {
                    kind: literal
                        .map(ExpressionKind::Literal)
                        .unwrap_or(ExpressionKind::Variable(value)),
                    location: token.location,
                })
            }
            TokenKind::Symbol(symbol) if symbol == "(" => {
                self.advance();
                let expression = self.parse_expression(0)?;
                self.expect_symbol(")", "expected ')' after expression")?;
                Ok(expression)
            }
            TokenKind::Symbol(symbol) if symbol == "[" => {
                self.advance();
                let values = self.parse_expression_list("]")?;
                Ok(Expression {
                    kind: ExpressionKind::Array(values),
                    location: token.location,
                })
            }
            TokenKind::Symbol(symbol) if symbol == "{" => {
                self.advance();
                self.skip_newlines();
                let mut entries = Vec::new();
                while !self.check_symbol("}") {
                    let key_token = self.current().clone();
                    let key = match key_token.kind {
                        TokenKind::Identifier(key) | TokenKind::String(key) => {
                            self.advance();
                            key
                        }
                        _ => return Err((key_token.location, "expected a map key".to_string())),
                    };
                    self.expect_symbol(":", "expected ':' after map key")?;
                    let value = self.parse_expression(0)?;
                    entries.push((key, value));
                    self.skip_newlines();
                    if !self.take_symbol(",") {
                        break;
                    }
                    self.skip_newlines();
                }
                self.expect_symbol("}", "expected '}' after map literal")?;
                Ok(Expression {
                    kind: ExpressionKind::Map(entries),
                    location: token.location,
                })
            }
            _ => Err((token.location, "expected an expression".to_string())),
        }
    }

    fn parse_expression_list(
        &mut self,
        closing: &str,
    ) -> Result<Vec<Expression>, (Location, String)> {
        self.skip_newlines();
        let mut values = Vec::new();
        while !self.check_symbol(closing) {
            values.push(self.parse_expression(0)?);
            self.skip_newlines();
            if !self.take_symbol(",") {
                break;
            }
            self.skip_newlines();
        }
        self.expect_symbol(closing, format!("expected '{closing}' after values"))?;
        Ok(values)
    }

    fn parse_arguments_after_open(&mut self) -> Result<Vec<Expression>, (Location, String)> {
        self.parse_expression_list(")")
    }

    fn parse_function_tail(&mut self) -> Result<(Vec<String>, Vec<Statement>), (Location, String)> {
        self.expect_symbol("(", "expected '(' before function parameters")?;
        let parameters = self.parse_parameters_after_open()?;
        let body = self.parse_block()?;
        Ok((parameters, body))
    }

    fn parse_parameters_after_open(&mut self) -> Result<Vec<String>, (Location, String)> {
        let mut parameters = Vec::new();
        let mut seen = std::collections::HashSet::new();
        self.skip_newlines();
        while !self.check_symbol(")") {
            let location = self.current().location;
            let name = self.expect_identifier("expected a parameter name")?;
            if !seen.insert(name.clone()) {
                return Err((location, format!("duplicate parameter '{name}'")));
            }
            parameters.push(name);
            self.skip_newlines();
            if !self.take_symbol(",") {
                break;
            }
            self.skip_newlines();
        }
        self.expect_symbol(")", "expected ')' after parameters")?;
        Ok(parameters)
    }

    fn parse_event_name(&mut self) -> Result<String, (Location, String)> {
        let mut name = self.expect_identifier("expected an event name")?;
        while self.take_symbol(".") {
            name.push('.');
            name.push_str(&self.expect_identifier("expected an event name after '.'")?);
        }
        Ok(name)
    }

    fn parse_block(&mut self) -> Result<Vec<Statement>, (Location, String)> {
        self.expect_symbol("{", "expected '{' to start block")?;
        self.enter_nesting()?;
        let result = (|| {
            let mut statements = Vec::new();
            self.skip_separators();
            while !self.check_symbol("}") && !self.at_eof() {
                statements.push(self.parse_statement()?);
                self.require_statement_end()?;
                self.skip_separators();
            }
            self.expect_symbol("}", "expected '}' to close block")?;
            Ok(statements)
        })();
        self.nesting -= 1;
        result
    }

    fn enter_nesting(&mut self) -> Result<(), (Location, String)> {
        if self.nesting >= MAX_PARSE_DEPTH {
            return Err((
                self.current().location,
                "maximum parser nesting exceeded".to_string(),
            ));
        }
        self.nesting += 1;
        Ok(())
    }

    fn require_statement_end(&mut self) -> Result<(), (Location, String)> {
        if self.at_statement_end() {
            Ok(())
        } else {
            Err((
                self.current().location,
                "expected a newline or ';' after statement".to_string(),
            ))
        }
    }

    fn at_statement_end(&self) -> bool {
        matches!(self.current().kind, TokenKind::Newline | TokenKind::Eof)
            || self.check_symbol(";")
            || self.check_symbol("}")
    }

    fn skip_separators(&mut self) {
        while matches!(self.current().kind, TokenKind::Newline) || self.check_symbol(";") {
            self.advance();
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.current().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    fn current_symbol_or_keyword(&self) -> Option<String> {
        match &self.current().kind {
            TokenKind::Symbol(value) => Some(value.clone()),
            TokenKind::Identifier(value) if matches!(value.as_str(), "and" | "or") => {
                Some(value.clone())
            }
            _ => None,
        }
    }

    fn take_keyword(&mut self, keyword: &str) -> bool {
        if matches!(&self.current().kind, TokenKind::Identifier(value) if value == keyword) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn previous_keyword(&self, keyword: &str) -> bool {
        matches!(&self.previous().kind, TokenKind::Identifier(value) if value == keyword)
    }

    fn take_symbol(&mut self, symbol: &str) -> bool {
        if self.check_symbol(symbol) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn check_symbol(&self, symbol: &str) -> bool {
        matches!(&self.current().kind, TokenKind::Symbol(value) if value == symbol)
    }

    fn expect_symbol(
        &mut self,
        symbol: &str,
        message: impl Into<String>,
    ) -> Result<(), (Location, String)> {
        if self.take_symbol(symbol) {
            Ok(())
        } else {
            Err((self.current().location, message.into()))
        }
    }

    fn expect_identifier(&mut self, message: &str) -> Result<String, (Location, String)> {
        let token = self.current().clone();
        if let TokenKind::Identifier(value) = token.kind {
            self.advance();
            Ok(value)
        } else {
            Err((token.location, message.to_string()))
        }
    }

    fn at_eof(&self) -> bool {
        matches!(self.current().kind, TokenKind::Eof)
    }

    fn current(&self) -> &Token {
        &self.tokens[self.index.min(self.tokens.len() - 1)]
    }

    fn previous(&self) -> &Token {
        &self.tokens[self.index.saturating_sub(1)]
    }

    fn advance(&mut self) -> &Token {
        let index = self.index;
        if !self.at_eof() {
            self.index += 1;
        }
        &self.tokens[index]
    }
}

fn binary_precedence(operator: &str) -> Option<(u8, bool)> {
    match operator {
        "??" => Some((1, true)),
        "or" => Some((2, false)),
        "and" => Some((3, false)),
        "==" | "!=" => Some((4, false)),
        ">" | ">=" | "<" | "<=" => Some((5, false)),
        "+" | "-" => Some((6, false)),
        "*" | "/" | "%" => Some((7, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::set_mod_enabled;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "mtt-mml-{label}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn script(source: &str) -> MmlScript {
        MmlScript {
            mod_id: "test.mod".to_string(),
            path: "scripts/test.mml".to_string(),
            source: source.to_string(),
        }
    }

    #[test]
    fn executes_baseline_values_functions_loops_and_logs() {
        let mut runtime = MmlRuntime::new();
        runtime
            .execute_script(&script(
                r#"
const LIMIT = 3
function label(value) {
    return "count=" + string(value)
}
let total = 0
for item in range(0, LIMIT) {
    set total = total + item
}
if total == 3 {
    log.info(label(total))
} else {
    log.error("wrong")
}
"#,
            ))
            .unwrap();

        assert_eq!(runtime.logs().len(), 1);
        assert_eq!(runtime.logs()[0].message, "count=3");
        assert_eq!(runtime.logs()[0].level, "info");
        assert_eq!(runtime.logs()[0].mod_id, "test.mod");
    }

    #[test]
    fn dispatches_event_handlers_to_registered_host_functions() {
        let mut runtime = MmlRuntime::new();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let output = seen.clone();
        runtime.register_function("game.notify", move |arguments| {
            output.borrow_mut().push(arguments.to_vec());
            Ok(MmlValue::Nil)
        });
        runtime
            .execute_script(&script(
                r#"
on game.ready(player) {
    game.notify(player.name)
}
"#,
            ))
            .unwrap();

        let mut player = BTreeMap::new();
        player.insert("name".to_string(), MmlValue::String("Taco".to_string()));
        let errors = runtime.dispatch_event("game.ready", &[MmlValue::Map(player)]);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            seen.borrow().as_slice(),
            &[vec![MmlValue::String("Taco".to_string())]]
        );
    }

    #[test]
    fn unknown_host_function_is_a_source_located_error() {
        let mut runtime = MmlRuntime::new();
        let error = runtime
            .execute_script(&script("missing.api()"))
            .unwrap_err();
        assert_eq!(error.line, 1);
        assert_eq!(error.mod_id, "test.mod");
        assert!(error.message.contains("unknown function 'missing.api'"));
    }

    #[test]
    fn parse_errors_keep_the_installed_mod_and_script_path() {
        let mut runtime = MmlRuntime::new();
        let error = runtime.execute_script(&script("let value =")).unwrap_err();
        assert_eq!(error.mod_id, "test.mod");
        assert_eq!(error.script_path, "scripts/test.mml");
        assert!(error.line > 0);
    }

    #[test]
    fn runaway_loop_stops_at_execution_budget() {
        let mut runtime = MmlRuntime::new();
        runtime.set_max_execution_steps(100);
        let error = runtime
            .execute_script(&script("while true {\n}\n"))
            .unwrap_err();
        assert!(error.message.contains("step limit"));
    }

    #[test]
    fn string_growth_is_bounded_during_execution() {
        let mut runtime = MmlRuntime::new();
        let error = runtime
            .execute_script(&script(
                "let text = \"x\"\nwhile true {\n    set text = text + text\n}\n",
            ))
            .unwrap_err();
        assert!(error.message.contains("1 MiB size limit"));
    }

    #[test]
    fn replacement_size_is_checked_before_allocating_output() {
        let error = replace_limited("aaaa", "a", "1234", 10).unwrap_err();
        assert!(error.contains("size limit"));
    }

    #[test]
    fn parser_rejects_deep_unary_and_member_chains() {
        let unary = format!("let value = {}1", "-".repeat(MAX_PARSE_DEPTH + 1));
        let error = MmlProgram::parse(&unary).unwrap_err();
        assert!(error.message.contains("maximum parser nesting"));

        let members = format!("let value = root{}", ".part".repeat(MAX_PARSE_DEPTH + 1));
        let error = MmlProgram::parse(&members).unwrap_err();
        assert!(error.message.contains("expression chain depth"));
    }

    #[test]
    fn discovers_only_script_files_inside_valid_installed_mods() {
        let root = temp_dir("folder");
        let mods = root.join("mods");
        let installed = mods.join("installed");
        fs::create_dir_all(installed.join("scripts").join("nested")).unwrap();
        fs::write(
            installed.join("moddata.xml"),
            "<moddata id=\"installed\" name=\"Installed\"/>",
        )
        .unwrap();
        fs::write(
            installed.join("scripts").join("nested").join("start.MML"),
            "print(\"inside\")",
        )
        .unwrap();
        fs::create_dir_all(mods.join("not-a-mod").join("scripts")).unwrap();
        fs::write(
            mods.join("not-a-mod").join("scripts").join("outside.mml"),
            "print(\"outside\")",
        )
        .unwrap();
        fs::write(mods.join("random.mml"), "print(\"random\")").unwrap();

        let report = load_mod_scripts(&mods);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.scripts.len(), 1);
        assert_eq!(report.scripts[0].mod_id, "installed");
        assert!(report.scripts[0].path.ends_with("start.MML"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disabled_mod_scripts_are_ignored_until_the_mod_is_enabled() {
        let root = temp_dir("disabled");
        let mods = root.join("mods");
        let installed = mods.join("disabled_mod");
        fs::create_dir_all(installed.join("scripts")).unwrap();
        fs::write(
            installed.join("moddata.xml"),
            "<moddata id=\"disabled_mod\" name=\"Disabled Mod\"/>",
        )
        .unwrap();
        fs::write(
            installed.join("scripts").join("main.mml"),
            "print(\"loaded\")",
        )
        .unwrap();

        let (installed_mods, warnings) = scan_mods(&mods);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(load_mod_scripts(&mods).scripts.len(), 1);
        set_mod_enabled(&mods, &installed_mods[0], false).expect("disable mod");
        assert!(load_mod_scripts(&mods).scripts.is_empty());

        let (installed_mods, warnings) = scan_mods(&mods);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!installed_mods[0].enabled);
        set_mod_enabled(&mods, &installed_mods[0], true).expect("enable mod");
        assert_eq!(load_mod_scripts(&mods).scripts.len(), 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_zip_mod_scripts_without_extracting() {
        let root = temp_dir("zip");
        fs::create_dir_all(&root).unwrap();
        let archive_path = root.join("zipped.zip");
        let file = fs::File::create(&archive_path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file("moddata.xml", SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(b"<moddata id=\"zipped\" name=\"Zipped\"/>")
            .unwrap();
        archive
            .start_file("scripts/main.mml", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"print(\"zip\")").unwrap();
        archive.finish().unwrap();

        let wrapped_path = root.join("wrapped.zip");
        let file = fs::File::create(&wrapped_path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file("wrapped/moddata.xml", SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(b"<moddata id=\"wrapped\" name=\"Wrapped\"/>")
            .unwrap();
        archive
            .start_file("wrapped/scripts/inside.mml", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"print(\"wrapped\")").unwrap();
        archive.finish().unwrap();

        let report = load_mod_scripts(&root);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.scripts.len(), 2);
        assert!(report
            .scripts
            .iter()
            .any(|script| script.source == "print(\"zip\")"));
        assert!(report
            .scripts
            .iter()
            .any(|script| script.source == "print(\"wrapped\")"));
        assert!(!root.join("scripts").exists());
        assert!(!root.join("wrapped").exists());
        let _ = fs::remove_dir_all(root);
    }
}
