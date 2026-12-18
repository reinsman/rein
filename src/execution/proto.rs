//! Native in-process execution protocol types (replaces legacy Hub protobuf definitions).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum BackendKind {
    #[default]
    Unspecified = 0,
    Native = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum RunState {
    #[default]
    Unspecified = 0,
    Queued = 1,
    Dispatched = 2,
    Running = 3,
    WaitingInput = 4,
    WaitingApproval = 5,
    Completed = 6,
    Failed = 7,
    Cancelled = 8,
}

impl RunState {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Queued,
            2 => Self::Dispatched,
            3 => Self::Running,
            4 => Self::WaitingInput,
            5 => Self::WaitingApproval,
            6 => Self::Completed,
            7 => Self::Failed,
            8 => Self::Cancelled,
            _ => Self::Unspecified,
        }
    }

    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "RUN_STATE_UNSPECIFIED",
            Self::Queued => "RUN_STATE_QUEUED",
            Self::Dispatched => "RUN_STATE_DISPATCHED",
            Self::Running => "RUN_STATE_RUNNING",
            Self::WaitingInput => "RUN_STATE_WAITING_INPUT",
            Self::WaitingApproval => "RUN_STATE_WAITING_APPROVAL",
            Self::Completed => "RUN_STATE_COMPLETED",
            Self::Failed => "RUN_STATE_FAILED",
            Self::Cancelled => "RUN_STATE_CANCELLED",
        }
    }
}

impl TryFrom<i32> for RunState {
    type Error = ();
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        let state = Self::from_i32(value);
        if value != 0 && state == Self::Unspecified {
            Err(())
        } else {
            Ok(state)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum CommandAckState {
    #[default]
    Unspecified = 0,
    Received = 1,
    Applied = 2,
    Rejected = 3,
}

impl CommandAckState {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Received,
            2 => Self::Applied,
            3 => Self::Rejected,
            _ => Self::Unspecified,
        }
    }

    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "COMMAND_ACK_STATE_UNSPECIFIED",
            Self::Received => "COMMAND_ACK_STATE_RECEIVED",
            Self::Applied => "COMMAND_ACK_STATE_APPLIED",
            Self::Rejected => "COMMAND_ACK_STATE_REJECTED",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRef {
    pub run_id: String,
    pub attempt_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub attempt_id: String,
    pub agent_id: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLease {
    pub run: Option<Run>,
    pub prompt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelCommand {
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionCommand {
    pub instruction: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractionReplyCommand {
    pub interaction_id: String,
    pub response_json: Vec<u8>,
}

pub mod control_command {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub enum Payload {
        Cancel(super::CancelCommand),
        Instruction(super::InstructionCommand),
        InteractionReply(super::InteractionReplyCommand),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlCommand {
    pub command_id: String,
    pub attempt: Option<AttemptRef>,
    pub payload: Option<control_command::Payload>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAck {
    pub command_id: String,
    pub attempt: Option<AttemptRef>,
    pub state: i32,
    pub error_code: String,
}

impl CommandAck {
    pub fn state(&self) -> CommandAckState {
        CommandAckState::from_i32(self.state)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateEvent {
    pub state: i32,
}

impl StateEvent {
    pub fn state(&self) -> RunState {
        RunState::from_i32(self.state)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEvent {
    pub item_id: String,
    pub text: String,
    pub complete: bool,
    pub reasoning: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEvent {
    pub call_id: String,
    pub name: String,
    pub input_json: Vec<u8>,
    pub output_json: Vec<u8>,
    pub complete: bool,
    pub is_error: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractionEvent {
    pub interaction_id: String,
    pub approval_required: bool,
    pub method: String,
    pub parameters_json: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorEvent {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEvent {
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeExecutionRef {
    pub provider: String,
    pub session_ref: String,
    pub turn_id: String,
}

pub mod execution_ref {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub enum Backend {
        Native(super::NativeExecutionRef),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRef {
    pub backend: Option<execution_ref::Backend>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultEvent {
    pub state: i32,
    pub execution: Option<ExecutionRef>,
    pub execution_stopped: bool,
    pub output: String,
}

impl ResultEvent {
    pub fn state(&self) -> RunState {
        RunState::from_i32(self.state)
    }
}

pub mod execution_event {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub enum Payload {
        State(super::StateEvent),
        Text(super::TextEvent),
        Tool(super::ToolEvent),
        Interaction(super::InteractionEvent),
        Error(super::ErrorEvent),
        Usage(super::UsageEvent),
        Result(super::ResultEvent),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionEvent {
    pub attempt: Option<AttemptRef>,
    pub sequence: u64,
    pub payload: Option<execution_event::Payload>,
}
