//! Keep clap's command and option completions. Only intercept the first
//! positional argument of commands whose choices depend on the checkout.
use clap::CommandFactory;
use clap_complete::Shell;

pub fn generate(shell: Shell) -> anyhow::Result<()> {
    let mut cli = super::Cli::command();
    let hook = match shell {
        Shell::Bash => {
            r#"
    if [[ $COMP_CWORD -ge 3 && ${COMP_WORDS[COMP_CWORD]} != -* ]]; then
        COMPREPLY=()
        _fitz_names "${COMP_WORDS[@]:1:COMP_CWORD-1}" && return 0
    fi"#
        }
        Shell::Zsh => {
            r#"
    if (( CURRENT >= 4 )) && [[ $PREFIX != -* ]]; then
        _fitz_names "${(@Q)words[2,CURRENT-1]}" && return 0
    fi"#
        }
        _ => {
            clap_complete::generate(shell, &mut cli, "fitz", &mut std::io::stdout());
            return Ok(());
        }
    };
    let mut output = Vec::new();
    clap_complete::generate(shell, &mut cli, "fitz", &mut output);
    let generated = String::from_utf8(output)?;
    let (header, body) = generated
        .split_once("_fitz() {")
        .ok_or_else(|| anyhow::anyhow!("missing fitz completion function"))?;
    let names = include_str!("completion.sh");
    print!("{header}{names}\n_fitz() {{{hook}{body}");
    Ok(())
}
