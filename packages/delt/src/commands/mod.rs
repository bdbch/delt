mod init;
mod new;
mod pre;
mod release;

pub(crate) use init::ignore_receipts;
pub use init::init;
pub use new::new;
pub use pre::{pre, pre_status};
pub use release::{bump, check, release};

fn prompt_error(error: inquire::InquireError) -> crate::error::DeltError {
  crate::error::DeltError::Cli(error.to_string())
}
