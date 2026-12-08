//! What a session is doing, as the workspace knows it: in the words of
//! the session's own kind, with one reading of them that is the same for
//! every kind -- whether the session waits on its owner, and for what.

/// What a session is doing, in what words, since when, and whether its
/// owner has looked at it since. Not persisted: a reattached session says
/// what it is doing again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionActivity {
    pub doing: Doing,
    /// What the session does or asks, in a line of its own words: what a
    /// program says with its report, the command an agent waits to be
    /// allowed, why it failed. It changes under the same `doing`, and no
    /// change of it makes the session's state another.
    pub detail: Option<String>,
    /// When the session came to be doing this, in milliseconds since the
    /// Unix epoch.
    pub since_ms: u64,
    /// Whether the session has been looked at since it came to be doing
    /// this. A session that finished says so until it is given more to
    /// do, looked at or not, so what is still news is kept here.
    pub seen: bool,
}

/// What a session is doing, in its own kind's words.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Doing {
    /// A terminal session: what the program in it says of its own state.
    Program(ProgramStatus),
    /// A session an extension hosts: what the extension says of it.
    Hosted(HostedActivity),
}

/// What a session an extension hosts is doing, as the extension reads it
/// (`horizon:ui/hosted-sessions`' summary): in its kind's own word, with
/// the reading that is the same for every kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostedActivity {
    /// The program the session runs on, as its host names it.
    pub app: Option<String>,
    /// That program's icon, an SVG's text, as its host gives it.
    pub icon: Option<String>,
    /// What it is doing, in its kind's word.
    pub state: String,
    /// What it waits on its owner for, if it does.
    pub attention: Option<Attention>,
    /// Whether it is at work.
    pub working: bool,
    /// Whether there is a session at the other end: one not heard from,
    /// out of reach or ended is none.
    pub present: bool,
    /// Whether it finished something its owner has not looked at yet.
    pub finished: bool,
}

impl HostedActivity {
    /// A session the workspace cannot reach.
    pub fn unavailable() -> Self {
        Self {
            state: "unavailable".to_string(),
            app: None,
            icon: None,
            attention: None,
            working: false,
            present: false,
            finished: false,
        }
    }
}

/// A program's report of its own state over OSC 7501, the Program Status
/// Protocol, in the protocol's own words (`horizon-terminal-core`'s
/// `TerminalProgramStatus`). Only while a program in the terminal reports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    /// What the program waits for. Only with [`ProgramState::Blocked`],
    /// and not always then.
    pub blocked_on: Option<BlockedOn>,
    /// The program's name for itself, such as `claude-code`.
    pub app: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramState {
    /// At rest, waiting for the next instruction.
    Idle,
    Working,
    /// Finished a piece of work.
    Done,
    /// Cannot go on until the user does something.
    Blocked,
    /// Failed and stopped.
    Error,
}

/// What a blocked program is waiting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockedOn {
    Permission,
    Question,
    Auth,
}

/// What a session waits on its owner for: the reading that is the same
/// for every kind of session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attention {
    /// Something it wants to do is to be allowed or refused.
    Approval,
    /// A question is to be answered, or it is to be told to go on.
    Input,
    /// A login or a credential is to be given.
    Login,
    /// It cannot go on, and does not say what for.
    Blocked,
    /// It failed and stopped.
    Failed,
    /// It finished, and what it finished has not been looked at.
    Unseen,
}

impl ProgramState {
    const ALL: [Self; 5] = [
        Self::Idle,
        Self::Working,
        Self::Done,
        Self::Blocked,
        Self::Error,
    ];

    /// The state a word of the protocol's names.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.label() == label)
    }

    /// The protocol's word for the state.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Error => "error",
        }
    }
}

impl BlockedOn {
    const ALL: [Self; 3] = [Self::Permission, Self::Question, Self::Auth];

    /// What a word of the protocol's says is waited for.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|on| on.label() == label)
    }

    /// The protocol's word for what is waited for.
    pub fn label(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Auth => "auth",
        }
    }
}

impl Attention {
    const ALL: [Self; 6] = [
        Self::Approval,
        Self::Input,
        Self::Login,
        Self::Blocked,
        Self::Failed,
        Self::Unseen,
    ];

    /// The attention a label names.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|attention| attention.label() == label)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Input => "input",
            Self::Login => "login",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::Unseen => "unseen",
        }
    }
}

impl Doing {
    /// Whether this is something a session does: not being unheard from,
    /// out of reach, or ended.
    pub fn present(&self) -> bool {
        match self {
            Self::Program(_) => true,
            Self::Hosted(hosted) => hosted.present,
        }
    }

    /// Whether this is being at work.
    pub fn working(&self) -> bool {
        match self {
            Self::Program(program) => program.state == ProgramState::Working,
            Self::Hosted(hosted) => hosted.working,
        }
    }
}

impl SessionActivity {
    /// The session's state in its own kind's word.
    pub fn state(&self) -> &str {
        match &self.doing {
            Doing::Program(program) => program.state.label(),
            Doing::Hosted(hosted) => &hosted.state,
        }
    }

    /// What the session waits on its owner for, if it does.
    pub fn attention(&self) -> Option<Attention> {
        let unseen = (!self.seen).then_some(Attention::Unseen);
        match &self.doing {
            Doing::Program(program) => match program.state {
                ProgramState::Blocked => Some(match program.blocked_on {
                    Some(BlockedOn::Permission) => Attention::Approval,
                    Some(BlockedOn::Question) => Attention::Input,
                    Some(BlockedOn::Auth) => Attention::Login,
                    None => Attention::Blocked,
                }),
                ProgramState::Error => Some(Attention::Failed),
                ProgramState::Done => unseen,
                ProgramState::Idle | ProgramState::Working => None,
            },
            Doing::Hosted(hosted) => match hosted.attention {
                Some(attention) => Some(attention),
                None => unseen.filter(|_| hosted.finished),
            },
        }
    }

    /// Whether the session is at work.
    pub fn working(&self) -> bool {
        self.doing.working()
    }

    /// Whether there is a session at the other end to be at rest: a hosted
    /// session not heard from, out of reach or ended is none.
    pub fn present(&self) -> bool {
        self.doing.present()
    }
}
