//! Profession-independent job contracts for Game3D.
//!
//! Professions register handlers by `job_type` and translate their own
//! gameplay events into objective progress. This module owns the contracts,
//! persistence and wallet payouts without depending on any profession.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::tool_placement::ToolPlacementState;
use crate::wallet::Wallet;

pub const PLAYER_1_JOB_OWNER: &str = crate::wallet::GAME3D_PLAYER_OWNER;
const MAX_JOB_PAYMENT: f64 = 1.0e15;

/// One XML-authored objective that a matching profession handler can advance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobObjectiveDefinition {
    pub id: String,
    pub objective_type: String,
    pub description: String,
    #[serde(default)]
    pub config: BTreeMap<String, String>,
}

/// A data-authored contract offered on the Game3D job board.
#[derive(Clone, Debug, PartialEq)]
pub struct JobDefinition {
    pub id: String,
    pub job_type: String,
    pub title: String,
    pub issuer: String,
    pub description: String,
    pub payment: f64,
    pub objectives: Vec<JobObjectiveDefinition>,
}

/// Runtime state for an objective in an accepted contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobObjective {
    pub definition: JobObjectiveDefinition,
    #[serde(default)]
    pub progress: Value,
    #[serde(default)]
    pub completed: bool,
}

/// Lifecycle state of an accepted contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobContractStatus {
    Active,
    Completed,
}

/// A player-owned snapshot of a job definition, independent of later XML edits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobContract {
    pub id: String,
    pub source_job_id: String,
    pub job_type: String,
    pub title: String,
    pub issuer: String,
    pub description: String,
    pub owner_id: String,
    pub payment: f64,
    pub objectives: Vec<JobObjective>,
    pub status: JobContractStatus,
    #[serde(default)]
    pub payment_settled: bool,
    #[serde(default)]
    pub payment_attempted: bool,
    #[serde(default)]
    pub payment_error: Option<String>,
}

/// An event emitted by gameplay or a profession-specific system.
///
/// The actor ID ensures multiplayer events can only advance that player's
/// contracts, even when multiple players accept the same definition.
#[derive(Clone, Debug, Message, PartialEq)]
pub struct JobEvent {
    pub actor_id: String,
    pub job_type: String,
    pub event_type: String,
    pub payload: Value,
}

/// Progress returned by a profession's objective handler.
#[derive(Clone, Debug, PartialEq)]
pub struct JobObjectiveUpdate {
    pub progress: Value,
    pub completed: bool,
}

/// A profession registers one handler for its `job_type`.
///
/// The handler owns objective semantics; the central manager only stores the
/// returned progress and completes/pays the contract when all objectives finish.
pub trait JobObjectiveHandler: Send + Sync + 'static {
    fn handle_event(
        &self,
        objective: &JobObjectiveDefinition,
        current_progress: &Value,
        event: &JobEvent,
    ) -> Result<Option<JobObjectiveUpdate>, String>;
}

type Handler = Arc<dyn JobObjectiveHandler>;

/// Result of dispatching one gameplay event to registered profession handlers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct JobEventReport {
    pub updated_objectives: usize,
    pub completed_contract_ids: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PaymentReport {
    paid_contract_ids: Vec<String>,
    warnings: Vec<String>,
}

/// Contract manager, XML catalog, and profession handler registry.
#[derive(Resource)]
pub struct JobSystem {
    definitions: BTreeMap<String, JobDefinition>,
    contracts: Vec<JobContract>,
    handlers: BTreeMap<String, Handler>,
    next_contract_id: u64,
}

impl Default for JobSystem {
    fn default() -> Self {
        Self {
            definitions: BTreeMap::new(),
            contracts: Vec::new(),
            handlers: BTreeMap::new(),
            next_contract_id: 1,
        }
    }
}

impl JobSystem {
    /// Parse a job catalog while retaining valid entries when individual jobs are invalid.
    pub fn from_xml(xml: &str) -> Result<(Self, Vec<String>), String> {
        let document = roxmltree::Document::parse(xml)
            .map_err(|error| format!("could not parse jobs XML: {error}"))?;
        let root = document.root_element();
        if root.tag_name().name() != "jobs" {
            return Err("jobs XML root element must be <jobs>".to_string());
        }

        let mut system = Self::default();
        let mut warnings = Vec::new();
        for node in root.children().filter(|node| node.is_element()) {
            if node.tag_name().name() != "job" {
                continue;
            }
            match parse_job_definition(node) {
                Ok(definition) => {
                    if system.definitions.contains_key(&definition.id) {
                        warnings.push(format!(
                            "duplicate job id '{}'; later definition skipped",
                            definition.id
                        ));
                    } else {
                        system.definitions.insert(definition.id.clone(), definition);
                    }
                }
                Err(error) => warnings.push(format!("job entry skipped: {error}")),
            }
        }
        Ok((system, warnings))
    }

    /// Load the repository-level `data/jobs.xml` catalog from common launch locations.
    pub fn load_default() -> Self {
        let path = find_jobs_file();
        let xml = match fs::read_to_string(&path) {
            Ok(xml) => xml,
            Err(error) => {
                crate::logging::warning(
                    "jobs",
                    &format!("Could not read job catalog '{}': {error}", path.display()),
                );
                return Self::default();
            }
        };
        match Self::from_xml(&xml) {
            Ok((system, warnings)) => {
                for warning in warnings {
                    crate::logging::warning("jobs", &warning);
                }
                crate::logging::note(
                    "jobs",
                    &format!("Loaded {} job definitions", system.definitions.len()),
                );
                system
            }
            Err(error) => {
                crate::logging::warning(
                    "jobs",
                    &format!("Job catalog '{}' was ignored: {error}", path.display()),
                );
                Self::default()
            }
        }
    }

    /// Read all available definitions in stable ID order.
    pub fn definitions(&self) -> impl Iterator<Item = &JobDefinition> {
        self.definitions.values()
    }

    /// Read accepted contracts in their stable acceptance order.
    pub fn contracts(&self) -> &[JobContract] {
        &self.contracts
    }

    /// Look up a job definition by its stable XML ID.
    pub fn definition(&self, id: &str) -> Option<&JobDefinition> {
        self.definitions.get(id)
    }

    /// Whether a profession has registered an objective handler for this type.
    pub fn has_handler(&self, job_type: &str) -> bool {
        self.handlers.contains_key(job_type)
    }

    /// Register the profession-owned handler for one job type.
    pub fn register_handler(
        &mut self,
        job_type: impl Into<String>,
        handler: impl JobObjectiveHandler,
    ) -> Result<(), String> {
        let job_type = job_type.into();
        if !valid_identifier(&job_type) {
            return Err(format!("invalid job type '{job_type}'"));
        }
        if self.handlers.contains_key(&job_type) {
            return Err(format!(
                "a handler for job type '{job_type}' is already registered"
            ));
        }
        self.handlers.insert(job_type, Arc::new(handler));
        Ok(())
    }

    /// Accept a definition for one stable player/owner ID.
    pub fn accept_job(&mut self, job_id: &str, owner_id: &str) -> Result<String, String> {
        let owner_id = owner_id.trim();
        if owner_id.is_empty() || owner_id.len() > 128 {
            return Err("job owner ID must contain between 1 and 128 characters".to_string());
        }
        let definition = self
            .definitions
            .get(job_id)
            .cloned()
            .ok_or_else(|| format!("job '{job_id}' is not available"))?;
        if self
            .contracts
            .iter()
            .any(|contract| contract.source_job_id == job_id && contract.owner_id == owner_id)
        {
            return Err(format!(
                "job '{job_id}' has already been accepted by this player"
            ));
        }
        let next_id = self
            .next_contract_id
            .checked_add(1)
            .ok_or_else(|| "contract ID counter is exhausted".to_string())?;
        let contract_id = format!("contract-{:06}", self.next_contract_id);
        self.next_contract_id = next_id;
        self.contracts.push(JobContract {
            id: contract_id.clone(),
            source_job_id: definition.id,
            job_type: definition.job_type,
            title: definition.title,
            issuer: definition.issuer,
            description: definition.description,
            owner_id: owner_id.to_string(),
            payment: definition.payment,
            objectives: definition
                .objectives
                .into_iter()
                .map(|definition| JobObjective {
                    definition,
                    progress: Value::Null,
                    completed: false,
                })
                .collect(),
            status: JobContractStatus::Active,
            payment_settled: false,
            payment_attempted: false,
            payment_error: None,
        });
        Ok(contract_id)
    }

    /// Apply one event to matching active contracts and update objective state.
    pub fn handle_event(&mut self, event: &JobEvent) -> JobEventReport {
        let mut report = JobEventReport::default();
        if event.actor_id.trim().is_empty()
            || !valid_identifier(&event.job_type)
            || !valid_identifier(&event.event_type)
        {
            report
                .warnings
                .push("job event has an invalid actor, job type, or event type".to_string());
            return report;
        }
        let Some(handler) = self.handlers.get(&event.job_type).cloned() else {
            return report;
        };

        for contract in self.contracts.iter_mut().filter(|contract| {
            contract.status == JobContractStatus::Active
                && contract.job_type == event.job_type
                && contract.owner_id == event.actor_id
        }) {
            for objective in contract
                .objectives
                .iter_mut()
                .filter(|objective| !objective.completed)
            {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    handler.handle_event(&objective.definition, &objective.progress, event)
                }));
                match result {
                    Ok(Ok(Some(update))) => {
                        objective.progress = update.progress;
                        objective.completed = update.completed;
                        report.updated_objectives += 1;
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => report.warnings.push(format!(
                        "handler '{}' failed on contract '{}' objective '{}': {error}",
                        event.job_type, contract.id, objective.definition.id
                    )),
                    Err(_) => report.warnings.push(format!(
                        "handler '{}' panicked on contract '{}' objective '{}'",
                        event.job_type, contract.id, objective.definition.id
                    )),
                }
            }
        }

        for contract in self.contracts.iter_mut().filter(|contract| {
            contract.status == JobContractStatus::Active
                && !contract.objectives.is_empty()
                && contract
                    .objectives
                    .iter()
                    .all(|objective| objective.completed)
        }) {
            contract.status = JobContractStatus::Completed;
            report.completed_contract_ids.push(contract.id.clone());
        }
        report
    }

    /// Pay completed contracts once, retaining failed payouts for an explicit retry.
    fn settle_completed_payments(&mut self, wallet: &mut Wallet) -> PaymentReport {
        let mut report = PaymentReport::default();
        for contract in self.contracts.iter_mut().filter(|contract| {
            contract.status == JobContractStatus::Completed
                && !contract.payment_settled
                && !contract.payment_attempted
        }) {
            contract.payment_attempted = true;
            if contract.payment == 0.0 {
                contract.payment_settled = true;
                contract.payment_error = None;
                report.paid_contract_ids.push(contract.id.clone());
                continue;
            }
            match wallet.credit(&contract.owner_id, contract.payment) {
                Ok(_) => {
                    contract.payment_settled = true;
                    contract.payment_error = None;
                    report.paid_contract_ids.push(contract.id.clone());
                }
                Err(error) => {
                    contract.payment_error = Some(error.clone());
                    report.warnings.push(format!(
                        "payment for contract '{}' could not be settled: {error}",
                        contract.id
                    ));
                }
            }
        }
        report
    }

    /// Retry a failed payout for the owning player.
    pub fn retry_payment(
        &mut self,
        contract_id: &str,
        owner_id: &str,
        wallet: &mut Wallet,
    ) -> Result<(), String> {
        let contract = self
            .contracts
            .iter_mut()
            .find(|contract| contract.id == contract_id && contract.owner_id == owner_id)
            .ok_or_else(|| format!("contract '{contract_id}' was not found for this player"))?;
        if contract.status != JobContractStatus::Completed {
            return Err("only completed contracts can be paid".to_string());
        }
        if contract.payment_settled {
            return Ok(());
        }
        contract.payment_attempted = false;
        contract.payment_error = None;
        self.settle_completed_payments(wallet);
        if let Some(error) = self
            .contracts
            .iter()
            .find(|contract| contract.id == contract_id && contract.owner_id == owner_id)
            .and_then(|contract| contract.payment_error.as_ref())
        {
            return Err(error.clone());
        }
        Ok(())
    }
}

fn find_jobs_file() -> PathBuf {
    let working_directory = std::env::current_dir().ok();
    let executable_directory = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    for start in [working_directory, executable_directory]
        .into_iter()
        .flatten()
    {
        for parent in start.ancestors() {
            let candidate = parent.join("data").join("jobs.xml");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|root| root.join("data").join("jobs.xml"))
        .unwrap_or_else(|| PathBuf::from("data").join("jobs.xml"))
}

fn parse_job_definition(node: roxmltree::Node<'_, '_>) -> Result<JobDefinition, String> {
    let id = node
        .attribute("id")
        .or_else(|| node.attribute("job_id"))
        .map(str::to_string)
        .or_else(|| child_text(node, &["job_id"]))
        .ok_or_else(|| "missing job ID".to_string())?;
    let job_type = node
        .attribute("job_type")
        .map(str::to_string)
        .or_else(|| child_text(node, &["job_type"]))
        .unwrap_or_else(|| "legacy".to_string());
    if !valid_identifier(&id) || !valid_identifier(&job_type) {
        return Err(format!("job '{id}' has an invalid ID or job type"));
    }
    let title = child_text(node, &["title", "job_title"])
        .ok_or_else(|| format!("job '{id}' has no title"))?;
    let issuer = child_text(node, &["issuer", "job_issued_by"])
        .ok_or_else(|| format!("job '{id}' has no issuer"))?;
    let description = child_text(node, &["description", "job_description"])
        .ok_or_else(|| format!("job '{id}' has no description"))?;
    let payment_element = child_element(node, &["payment", "job_payment"])
        .ok_or_else(|| format!("job '{id}' has no payment"))?;
    let raw_payment = payment_element
        .text()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| payment_element.attribute("amount"))
        .ok_or_else(|| format!("job '{id}' has an empty payment"))?;
    let payment = if raw_payment.eq_ignore_ascii_case("none") {
        0.0
    } else {
        raw_payment
            .parse::<f64>()
            .map_err(|_| format!("job '{id}' has an invalid payment"))?
    };
    if !payment.is_finite() || !(0.0..=MAX_JOB_PAYMENT).contains(&payment) {
        return Err(format!(
            "job '{id}' payment must be between 0 and {MAX_JOB_PAYMENT:.0}"
        ));
    }

    let mut objectives = Vec::new();
    if let Some(objectives_node) = child_element(node, &["objectives"]) {
        for objective in objectives_node
            .children()
            .filter(|child| child.is_element() && child.tag_name().name() == "objective")
        {
            objectives.push(parse_objective(objective, &id)?);
        }
    }
    if objectives.is_empty() {
        if let Some(trigger) = child_text(node, &["job_completion_trigger"]) {
            if !trigger.eq_ignore_ascii_case("none") {
                objectives.push(JobObjectiveDefinition {
                    id: "legacy_completion".to_string(),
                    objective_type: "legacy_completion".to_string(),
                    description: trigger.clone(),
                    config: BTreeMap::from([("trigger".to_string(), trigger)]),
                });
            }
        }
    }
    if objectives.is_empty() {
        return Err(format!("job '{id}' has no objectives"));
    }
    let mut objective_ids = BTreeSet::new();
    if objectives
        .iter()
        .any(|objective| !objective_ids.insert(objective.id.clone()))
    {
        return Err(format!("job '{id}' contains duplicate objective IDs"));
    }

    Ok(JobDefinition {
        id,
        job_type,
        title,
        issuer,
        description,
        payment,
        objectives,
    })
}

fn parse_objective(
    node: roxmltree::Node<'_, '_>,
    job_id: &str,
) -> Result<JobObjectiveDefinition, String> {
    let id = node
        .attribute("id")
        .ok_or_else(|| format!("job '{job_id}' has an objective without an ID"))?;
    let objective_type = node
        .attribute("type")
        .or_else(|| node.attribute("objective_type"))
        .ok_or_else(|| format!("job '{job_id}' objective '{id}' has no type"))?;
    let description = node
        .attribute("description")
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .map(str::to_string)
        .or_else(|| child_text(node, &["description"]))
        .ok_or_else(|| format!("job '{job_id}' objective '{id}' has no description"))?;
    if !valid_identifier(id) || !valid_identifier(objective_type) {
        return Err(format!(
            "job '{job_id}' objective '{id}' has an invalid ID or type"
        ));
    }

    let mut config = BTreeMap::new();
    for attribute in node.attributes() {
        if !["id", "type", "objective_type", "description"].contains(&attribute.name()) {
            config.insert(attribute.name().to_string(), attribute.value().to_string());
        }
    }
    if let Some(config_node) = child_element(node, &["config"]) {
        for attribute in config_node.attributes() {
            config.insert(attribute.name().to_string(), attribute.value().to_string());
        }
    }
    Ok(JobObjectiveDefinition {
        id: id.to_string(),
        objective_type: objective_type.to_string(),
        description,
        config,
    })
}

fn child_element<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    names: &[&str],
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && names.contains(&child.tag_name().name()))
}

fn child_text(node: roxmltree::Node<'_, '_>, names: &[&str]) -> Option<String> {
    child_element(node, names)
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
}

fn valid_contract(contract: &JobContract) -> bool {
    contract.id.starts_with("contract-")
        && valid_identifier(&contract.source_job_id)
        && valid_identifier(&contract.job_type)
        && !contract.title.trim().is_empty()
        && !contract.issuer.trim().is_empty()
        && !contract.owner_id.trim().is_empty()
        && contract.owner_id.len() <= 128
        && contract.payment.is_finite()
        && (0.0..=MAX_JOB_PAYMENT).contains(&contract.payment)
        && !contract.objectives.is_empty()
        && contract.objectives.iter().all(|objective| {
            valid_identifier(&objective.definition.id)
                && valid_identifier(&objective.definition.objective_type)
                && !objective.definition.description.trim().is_empty()
        })
        && (contract.status != JobContractStatus::Completed
            || contract
                .objectives
                .iter()
                .all(|objective| objective.completed))
        && (!contract.payment_settled || contract.status == JobContractStatus::Completed)
}

/// Save accepted contracts as the `jobs` Game3D save-provider section.
pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let system = world
        .get_resource::<JobSystem>()
        .ok_or_else(|| "job system is not initialized".to_string())?;
    Ok(serde_json::json!({
        "next_contract_id": system.next_contract_id,
        "contracts": system.contracts,
    }))
}

/// Restore valid contracts while preserving the live XML catalog and handlers.
pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let rows = state
        .get("contracts")
        .and_then(Value::as_array)
        .ok_or_else(|| "job save has no contracts list".to_string())?;
    let mut contracts = Vec::new();
    let mut ids = BTreeSet::new();
    let mut minimum_next_id = 1;
    for row in rows {
        let contract = match serde_json::from_value::<JobContract>(row.clone()) {
            Ok(contract) if valid_contract(&contract) => contract,
            Ok(contract) => {
                crate::logging::warning(
                    "jobs",
                    &format!("invalid saved contract '{}' skipped", contract.id),
                );
                continue;
            }
            Err(error) => {
                crate::logging::warning(
                    "jobs",
                    &format!("invalid saved contract skipped: {error}"),
                );
                continue;
            }
        };
        if !ids.insert(contract.id.clone()) {
            crate::logging::warning(
                "jobs",
                &format!("duplicate saved contract '{}' skipped", contract.id),
            );
            continue;
        }
        if let Some(sequence) = contract
            .id
            .strip_prefix("contract-")
            .and_then(|value| value.parse::<u64>().ok())
        {
            minimum_next_id = minimum_next_id.max(sequence.saturating_add(1));
        }
        contracts.push(contract);
    }

    let mut system = world
        .get_resource_mut::<JobSystem>()
        .ok_or_else(|| "job system is not initialized".to_string())?;
    system.contracts = contracts;
    system.next_contract_id = state
        .get("next_contract_id")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(minimum_next_id);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum JobSelection {
    Definition(String),
    Contract(String),
}

#[derive(Resource, Default)]
pub(crate) struct JobBoardMenu {
    pub(crate) open: bool,
    selection: Option<JobSelection>,
    status: Option<(String, bool)>,
}

/// Loads the catalog, exposes the event/handler API, and draws the job board.
pub(crate) struct JobPlugin;

impl Plugin for JobPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(JobSystem::load_default())
            .init_resource::<JobBoardMenu>()
            .add_message::<JobEvent>()
            .add_systems(Update, (process_job_events, settle_job_payments).chain())
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_job_board, job_board_menu).chain(),
            );
    }
}

fn process_job_events(mut events: MessageReader<JobEvent>, mut jobs: ResMut<JobSystem>) {
    for event in events.read() {
        let report = jobs.handle_event(event);
        for warning in report.warnings {
            crate::logging::warning("jobs", &warning);
        }
        for contract_id in report.completed_contract_ids {
            crate::logging::note(
                "jobs",
                &format!("Contract '{contract_id}' objectives completed"),
            );
        }
    }
}

fn settle_job_payments(mut jobs: ResMut<JobSystem>, wallet: Option<ResMut<Wallet>>) {
    let Some(mut wallet) = wallet else {
        return;
    };
    let report = jobs.settle_completed_payments(&mut wallet);
    for contract_id in report.paid_contract_ids {
        crate::logging::note(
            "jobs",
            &format!("Payment settled for contract '{contract_id}'"),
        );
    }
    for warning in report.warnings {
        crate::logging::warning("jobs", &warning);
    }
}

fn toggle_job_board(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<JobBoardMenu>,
    shop: Option<Res<ShopMenu>>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    placement: Option<Res<ToolPlacementState>>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if job_board_toggle_requested(&keys, typing)
        && !shop.as_ref().is_some_and(|shop| shop.open)
        && !walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        && !placement.as_ref().is_some_and(|placement| placement.active)
    {
        menu.open = !menu.open;
        menu.status = None;
    }
}

fn job_board_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::KeyJ)
}

fn job_board_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<JobBoardMenu>,
    mut jobs: ResMut<JobSystem>,
    mut wallet: Option<ResMut<Wallet>>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let definitions: Vec<JobDefinition> = jobs.definitions().cloned().collect();
    let contracts: Vec<JobContract> = jobs
        .contracts()
        .iter()
        .filter(|contract| contract.owner_id == PLAYER_1_JOB_OWNER)
        .cloned()
        .collect();
    if menu.selection.is_none() {
        menu.selection = definitions
            .first()
            .map(|definition| JobSelection::Definition(definition.id.clone()))
            .or_else(|| {
                contracts
                    .first()
                    .map(|contract| JobSelection::Contract(contract.id.clone()))
            });
    }

    let mut open = menu.open;
    egui::Window::new("Job Board (J)")
        .id("mtt_game3d_job_board".into())
        .default_pos([36.0, 76.0])
        .default_width(760.0)
        .default_height(500.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label("Browse contracts and track the work you have accepted.");
            ui.separator();
            ui.columns(2, |columns| {
                columns[0].set_min_width(230.0);
                columns[0].heading("Available jobs");
                egui::ScrollArea::vertical()
                    .id_salt("mtt_job_board_available")
                    .max_height(190.0)
                    .show(&mut columns[0], |ui| {
                        if definitions.is_empty() {
                            ui.weak("No job definitions were loaded.");
                        }
                        for definition in &definitions {
                            let taken = contracts
                                .iter()
                                .any(|contract| contract.source_job_id == definition.id);
                            let title = if taken {
                                format!("{}  ·  accepted", definition.title)
                            } else {
                                format!("{}  ·  ${:.0}", definition.title, definition.payment)
                            };
                            if ui
                                .selectable_label(
                                    menu.selection
                                        == Some(JobSelection::Definition(definition.id.clone())),
                                    title,
                                )
                                .clicked()
                            {
                                menu.selection =
                                    Some(JobSelection::Definition(definition.id.clone()));
                                menu.status = None;
                            }
                        }
                    });
                columns[0].separator();
                columns[0].heading("Your contracts");
                egui::ScrollArea::vertical()
                    .id_salt("mtt_job_board_contracts")
                    .max_height(190.0)
                    .show(&mut columns[0], |ui| {
                        if contracts.is_empty() {
                            ui.weak("You have not accepted a contract yet.");
                        }
                        for contract in &contracts {
                            let status = match contract.status {
                                JobContractStatus::Active => "active",
                                JobContractStatus::Completed => "completed",
                            };
                            if ui
                                .selectable_label(
                                    menu.selection
                                        == Some(JobSelection::Contract(contract.id.clone())),
                                    format!("{}  ·  {status}", contract.title),
                                )
                                .clicked()
                            {
                                menu.selection = Some(JobSelection::Contract(contract.id.clone()));
                                menu.status = None;
                            }
                        }
                    });

                columns[1].set_min_width(420.0);
                if let Some((message, is_error)) = &menu.status {
                    columns[1].colored_label(
                        if *is_error {
                            egui::Color32::LIGHT_RED
                        } else {
                            egui::Color32::LIGHT_GREEN
                        },
                        message,
                    );
                    columns[1].separator();
                }
                match menu.selection.clone() {
                    Some(JobSelection::Definition(id)) => {
                        if let Some(definition) = jobs.definition(&id).cloned() {
                            columns[1].heading(&definition.title);
                            columns[1].label(format!("Issued by: {}", definition.issuer));
                            columns[1].label(format!("Profession: {}", definition.job_type));
                            columns[1].label(format!(
                                "Payment on completion: ${:.2}",
                                definition.payment
                            ));
                            columns[1].label(&definition.description);
                            columns[1].separator();
                            columns[1].heading("Objectives");
                            for objective in &definition.objectives {
                                columns[1].label(format!(
                                    "- {} ({})",
                                    objective.description, objective.objective_type
                                ));
                            }
                            if !jobs.has_handler(&definition.job_type) {
                                columns[1].colored_label(
                                    egui::Color32::YELLOW,
                                    "This profession's objective handler is not connected yet.",
                                );
                            }
                            let taken = contracts
                                .iter()
                                .any(|contract| contract.source_job_id == definition.id);
                            if taken {
                                columns[1].weak("This job has already been accepted.");
                            } else if columns[1].button("Accept job").clicked() {
                                match jobs.accept_job(&definition.id, PLAYER_1_JOB_OWNER) {
                                    Ok(contract_id) => {
                                        menu.selection = Some(JobSelection::Contract(contract_id));
                                        menu.status = Some(("Job accepted.".to_string(), false));
                                    }
                                    Err(error) => menu.status = Some((error, true)),
                                }
                            }
                        }
                    }
                    Some(JobSelection::Contract(id)) => {
                        if let Some(contract) = jobs
                            .contracts()
                            .iter()
                            .find(|contract| contract.id == id)
                            .cloned()
                        {
                            columns[1].heading(&contract.title);
                            columns[1].label(format!("Issued by: {}", contract.issuer));
                            columns[1].label(format!("Profession: {}", contract.job_type));
                            columns[1].label(format!("Payment: ${:.2}", contract.payment));
                            columns[1].label(&contract.description);
                            columns[1].separator();
                            columns[1].heading("Objectives");
                            for objective in &contract.objectives {
                                let status = if objective.completed {
                                    "Complete"
                                } else {
                                    "In progress"
                                };
                                columns[1].label(format!(
                                    "{status}: {}",
                                    objective.definition.description
                                ));
                                if !objective.progress.is_null() {
                                    columns[1].weak(format!("Progress: {}", objective.progress));
                                }
                            }
                            if contract.status == JobContractStatus::Active
                                && !jobs.has_handler(&contract.job_type)
                            {
                                columns[1].colored_label(
                                    egui::Color32::YELLOW,
                                    "Progress will begin when this profession's handler is added.",
                                );
                            }
                            if contract.status == JobContractStatus::Completed {
                                if contract.payment_settled {
                                    columns[1].colored_label(
                                        egui::Color32::LIGHT_GREEN,
                                        "Contract complete — payment received.",
                                    );
                                } else if let Some(error) = &contract.payment_error {
                                    columns[1].colored_label(
                                        egui::Color32::LIGHT_RED,
                                        format!("Payment could not be settled: {error}"),
                                    );
                                    if columns[1].button("Retry payment").clicked() {
                                        let result = match wallet.as_deref_mut() {
                                            Some(wallet) => jobs.retry_payment(
                                                &contract.id,
                                                PLAYER_1_JOB_OWNER,
                                                wallet,
                                            ),
                                            None => Err("wallet is not initialized".to_string()),
                                        };
                                        menu.status = Some(match result {
                                            Ok(()) => ("Payment received.".to_string(), false),
                                            Err(error) => (error, true),
                                        });
                                    }
                                } else {
                                    columns[1].weak("Contract complete — payment is pending.");
                                }
                            }
                        }
                    }
                    None => {
                        columns[1].weak("Select a job to see its details.");
                    }
                }
            });
        });
    menu.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_JOBS: &str = r#"
        <jobs>
            <job id="survey_field" job_type="survey">
                <title>Survey the field</title>
                <issuer>Field Office</issuer>
                <description>Record a field sample.</description>
                <payment>300</payment>
                <objectives>
                    <objective id="sample_field" type="collect_samples" description="Collect one sample">
                        <config samples_required="1" area_id="north_field"/>
                    </objective>
                </objectives>
            </job>
        </jobs>
    "#;

    struct OneSampleHandler;

    impl JobObjectiveHandler for OneSampleHandler {
        fn handle_event(
            &self,
            objective: &JobObjectiveDefinition,
            current_progress: &Value,
            event: &JobEvent,
        ) -> Result<Option<JobObjectiveUpdate>, String> {
            if event.event_type != "survey.sampled" {
                return Ok(None);
            }
            let target = objective
                .config
                .get("samples_required")
                .ok_or_else(|| "missing sample requirement".to_string())?
                .parse::<u64>()
                .map_err(|error| error.to_string())?;
            let current = current_progress.as_u64().unwrap_or(0);
            let next = current.saturating_add(1).min(target);
            Ok(Some(JobObjectiveUpdate {
                progress: serde_json::json!(next),
                completed: next >= target,
            }))
        }
    }

    fn test_system() -> JobSystem {
        JobSystem::from_xml(TEST_JOBS).unwrap().0
    }

    #[test]
    fn xml_catalog_keeps_profession_data_generic_and_skips_bad_entries() {
        let xml = r#"
            <jobs>
                <job id="survey_field" job_type="survey">
                    <title>Survey</title><issuer>Town</issuer><description>Take samples</description>
                    <payment>300</payment>
                    <objectives>
                        <objective id="sample" type="collect" description="Collect a sample">
                            <config area="north" samples="3"/>
                        </objective>
                    </objectives>
                </job>
                <job id="broken" job_type="delivery">
                    <title>Broken</title><issuer>Town</issuer><description>Bad pay</description>
                    <payment>-5</payment>
                    <objectives><objective id="drop" type="deliver" description="Deliver"/></objectives>
                </job>
                <job id="survey_field" job_type="farming">
                    <title>Duplicate</title><issuer>Town</issuer><description>Duplicate</description>
                    <payment>5</payment>
                    <objectives><objective id="plant" type="plant" description="Plant"/></objectives>
                </job>
            </jobs>
        "#;
        let (jobs, warnings) = JobSystem::from_xml(xml).unwrap();

        let definition = jobs.definition("survey_field").unwrap();
        assert_eq!(definition.job_type, "survey");
        assert_eq!(definition.objectives[0].config["area"], "north");
        assert_eq!(definition.objectives[0].config["samples"], "3");
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn profession_handler_only_advances_its_players_contract_and_pays_once() {
        let mut jobs = test_system();
        jobs.register_handler("survey", OneSampleHandler).unwrap();
        let first = jobs.accept_job("survey_field", "player:one").unwrap();
        let second = jobs.accept_job("survey_field", "player:two").unwrap();
        assert!(jobs.accept_job("survey_field", "player:one").is_err());

        let unrelated_actor_event = JobEvent {
            actor_id: "player:two".to_string(),
            job_type: "survey".to_string(),
            event_type: "survey.sampled".to_string(),
            payload: Value::Null,
        };
        assert_eq!(
            jobs.handle_event(&unrelated_actor_event).updated_objectives,
            1
        );
        assert_eq!(
            jobs.contracts()
                .iter()
                .find(|contract| contract.id == second)
                .unwrap()
                .status,
            JobContractStatus::Completed
        );
        assert_eq!(
            jobs.contracts()
                .iter()
                .find(|contract| contract.id == first)
                .unwrap()
                .status,
            JobContractStatus::Active
        );

        let mut wallet = Wallet::default();
        let payments = jobs.settle_completed_payments(&mut wallet);
        assert_eq!(payments.paid_contract_ids, vec![second]);
        assert_eq!(wallet.balance("player:two"), 300.0);
        assert_eq!(wallet.balance("player:one"), 0.0);
        assert!(
            jobs.settle_completed_payments(&mut wallet)
                .paid_contract_ids
                .is_empty()
        );
        assert_eq!(wallet.balance("player:two"), 300.0);
    }

    #[test]
    fn job_save_round_trips_contract_progress_without_serializing_handlers() {
        let mut jobs = test_system();
        jobs.register_handler("survey", OneSampleHandler).unwrap();
        let contract_id = jobs.accept_job("survey_field", PLAYER_1_JOB_OWNER).unwrap();
        let event = JobEvent {
            actor_id: PLAYER_1_JOB_OWNER.to_string(),
            job_type: "survey".to_string(),
            event_type: "survey.sampled".to_string(),
            payload: Value::Null,
        };
        jobs.handle_event(&event);

        let mut world = World::new();
        world.insert_resource(jobs);
        let state = save_state(&world).unwrap();

        let mut restored_world = World::new();
        restored_world.insert_resource(test_system());
        load_state(&mut restored_world, &state).unwrap();
        let restored = restored_world.resource::<JobSystem>();
        let contract = restored
            .contracts()
            .iter()
            .find(|contract| contract.id == contract_id)
            .unwrap();
        assert_eq!(contract.objectives[0].progress, serde_json::json!(1));
        assert!(!restored.has_handler("survey"));
        restored_world
            .resource_mut::<JobSystem>()
            .register_handler("survey", OneSampleHandler)
            .unwrap();
        assert!(restored_world.resource::<JobSystem>().has_handler("survey"));
    }

    #[test]
    fn j_opens_the_board_only_when_egui_does_not_own_keyboard_input() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyJ);
        assert!(job_board_toggle_requested(&keys, false));
        assert!(!job_board_toggle_requested(&keys, true));
        keys.reset_all();
        keys.press(KeyCode::KeyI);
        assert!(!job_board_toggle_requested(&keys, false));
    }

    #[test]
    fn repository_xml_contains_examples_for_each_open_job_type() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("data")
            .join("jobs.xml");
        let xml = fs::read_to_string(path).unwrap();
        let (jobs, warnings) = JobSystem::from_xml(&xml).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        for job_type in ["survey", "delivery", "construction", "farming"] {
            assert!(
                jobs.definitions()
                    .any(|definition| definition.job_type == job_type)
            );
        }
    }
}
