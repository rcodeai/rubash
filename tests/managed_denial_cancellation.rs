use rubash::executor::{ExecuteError, Executor};
use rubash::lexer::tokenize;
use rubash::managed;
use rubash::parser::parse;

#[test]
fn sticky_managed_denial_cancels_the_next_shell_statement() {
    managed::begin_startup();
    managed::deny();
    assert!(managed::denied());

    let mut executor = Executor::new();
    let tokens = tokenize("only_assignment=must-not-run\n");
    let ast = parse(&tokens);
    let result = executor.execute_ast(&ast);
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "sticky denial must cancel the interpreter, got {result:?}"
    );
    assert!(!executor
        .env_vars_snapshot()
        .contains_key("only_assignment"));
}
