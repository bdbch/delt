fn main() {
  if let Err(error) = delt::run_with_args(std::env::args_os()) {
    eprintln!("Error: {error}");
    std::process::exit(1);
  }
}
