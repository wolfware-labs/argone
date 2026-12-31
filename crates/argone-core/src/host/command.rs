//! Run commands declared in a module's manifest.

use super::end::one_line;
use super::{Answer, Host, RequestError, Source};
use argone_policy::chain::Chain;
use argone_policy::module::ModuleId;
use wasmtime::component::Resource;

impl Host {
    /// Run a declared command because the user asked for it. The answer holds
    /// the module's own error as one line of text. An undeclared command returns
    /// [`RequestError::Unavailable`] and starts nothing. This makes no permission check.
    pub fn run_command(&self, module: &ModuleId, command: &str) -> Answer<Result<(), String>> {
        if !self.declares_command(module, command) {
            return Box::pin(async { Err(RequestError::Unavailable) });
        }
        let command = command.to_owned();
        self.request(
            module,
            Source::User,
            command.len(),
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let run = cx.with(|mut ctx| {
                        let interface = instance
                            .get_export_index(&mut ctx, None, "argone:core/commands@0.1.0")
                            .ok_or_else(|| wasmtime::Error::msg("missing commands interface"))?;
                        let run = instance
                            .get_export_index(&mut ctx, Some(&interface), "run")
                            .ok_or_else(|| wasmtime::Error::msg("missing command function run"))?;
                        instance.get_typed_func::<(Resource<Chain>, String), (Result<(), String>,)>(
                            ctx, &run,
                        )
                    })?;
                    let (answer,) = run.call_concurrent(cx, (caller, command)).await?;
                    let bytes = answer.as_ref().err().map_or(0, String::len);
                    Ok((answer.map_err(|text| one_line(&text)), bytes))
                })
            }),
        )
    }
}
