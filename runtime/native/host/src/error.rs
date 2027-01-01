use std::io;

#[derive(Debug)]
pub enum Error {
    State(&'static str),
    Project(&'static str),
    DispatchCapacity { active: usize, limit: usize },
    Invalid,
    UnsafeDirectory,
    Io(io::Error),
}

impl Error {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::State(_) => "state",
            Self::Project(_) | Self::DispatchCapacity { .. } => "project",
            Self::Invalid => "invalid",
            Self::UnsafeDirectory | Self::Io(_) => "io",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::State(message) | Self::Project(message) => message,
            Self::DispatchCapacity { .. } => "Слишком много активных задач",
            Self::Invalid => "Проверьте параметры операции",
            Self::UnsafeDirectory => "Unsafe state directory",
            Self::Io(_) => "Не удалось выполнить операцию",
        }
    }

    pub fn errno(&self) -> Option<i32> {
        match self {
            Self::Io(error) => error.raw_os_error().filter(|n| (1..=4095).contains(n)),
            _ => None,
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::State(_) | Self::UnsafeDirectory | Self::Io(_) => 503,
            Self::Project(_) | Self::DispatchCapacity { .. } => 409,
            Self::Invalid => 400,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
