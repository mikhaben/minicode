use minicode_connection::link::CommandError;

pub fn problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error) => error.message,
        other => other.to_string(),
    }
}
