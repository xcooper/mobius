# MOBIUS

A tool that integrates command-line interfaces with AI models.

## Get Started

Download the executable for your OS and place it in a directory included in your PATH.

Run `mobius init` to configure the tool and save the settings to the default location.

If you need a free API key, please try [Gemini](https://aistudio.google.com/apikey).
For example,
```bash
mobius init --provider gemini --api-key AIza... --model gemini-2.0-flash
```

### Shell Auto Complete

Enable AI-powered auto-completion triggered by the `CTRL+/` key with the prefix `ai:`. The AI-generated commands will consider your operating system.

The completion script calls `mobius complete --shell <shell>`, and the daemon writes the system prompt from the shell and system the command runs in.

[![asciicast](https://asciinema.org/a/MXys48AzqtkBTAfgd2jIK7eEj.svg)](https://asciinema.org/a/MXys48AzqtkBTAfgd2jIK7eEj)

> Note: The AI-generated commands are based on public knowledge. Verify them before pressing ENTER.
> Powershell on Linux is not supported.

To enable *AutoComplete*, add **Mobius** to your shell initialization file. Instructions for different platforms are below:

#### Windows

Edit your PowerShell profile `$PROFILE` (e.g.,
`C:\Users\username\Documents\PowerShell\Microsoft.PowerShell_profile.ps1`) and add:

```powershell
Invoke-Expression -Command (mobius auto-complete --shell power-shell | Out-String)
```

#### Linux or MAC

Edit the shell initialization file for your shell:

```bash
# For Bash, add this to .bashrc
source <(mobius auto-complete --shell bash)
```

```bash
# For Zsh, add this to .zshrc
source <(mobius auto-complete --shell zsh)
```

## Commands

### Chat

The `chat` command allows you to have a conversation with the AI. You can provide your message directly as an argument or pipe it from another command. This is useful for asking questions, generating text, or getting help with various tasks.

For example, you can ask a simple question like this:
```bash
mobius chat --prompt "What is the capital of France?"
```

You can also use it with other commands. For example, to ask the AI to explain a command's output:
```bash
ls -l | mobius chat --prompt "Explain what these file permissions mean"
```

The system prompt is written by the daemon for the shell and system the command runs in; a caller describes itself and sends no prompt of its own.

#### Sessions

Each call is answered on its own for now: earlier prompts are not sent to the AI. `--session` and `--new-session` are accepted but have no effect until conversation memory is wired into the agent.

### Complete

`mobius complete` answers with the shell command a prompt describes, which is what the `ai:` completion calls. It continues no conversation:
```bash
mobius complete --shell bash --prompt "list the files here, newest first"
```

## Daemon

`mobius chat` and `mobius complete` (and so auto-completion) are answered by a background daemon, which calls the AI provider. The first command that needs the daemon starts it, and it runs until you stop it. After an upgrade, the next command replaces the old daemon.

```bash
mobius daemon status  # show whether it is running
mobius daemon stop    # stop it, the next chat starts it again
mobius daemon run     # run it in the foreground, for debugging
```

The daemon reads the config file for every request, so `mobius init` takes effect immediately. Run `mobius daemon stop` after:

* changing environment variables such as `HTTPS_PROXY`, because the daemon keeps those it was started with
* rebuilding mobius from source without changing its version

Clients talk to the daemon through gRPC ([mobius.proto](proto/mobius/v1/mobius.proto)) on a random port of `127.0.0.1`. The port and the secret token that every call needs are in `daemon/daemon.json` next to the config file, and the log is in `daemon/daemon.log`.

## Config File

### Location

The configuration file is located in one of the following paths:

* Linux & Mac:
    * `$XDG_CONFIG_HOME/mobius/config.toml` (default: `~/.config/mobius/config.toml`)
* Windows:
  * `%APPDATA%\mobius\config.toml`
