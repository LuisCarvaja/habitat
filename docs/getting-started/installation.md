# Installation

Habitat is built from source for now; installers for macOS, Linux and
Windows will follow.

## Build

You need [Rust](https://rustup.rs) and Git.

```bash
git clone https://github.com/habitat-ai-labs/habitat
cd habitat
cargo run -q -- --help
```

In these docs, `habitat` means `cargo run -q --` inside the repository.

## Choose a model

Habitat works with any of these providers. Set the key of the one you use in
the terminal where you run Habitat:

| Provider | Variable | A mind looks like |
| --- | --- | --- |
| OpenRouter (hundreds of models) | `OPENROUTER_API_KEY` | `openrouter/deepseek/deepseek-v4.1-flash-1017` |
| Anthropic | `ANTHROPIC_API_KEY` | `anthropic/claude-sonnet-5-5` |
| OpenAI or compatible | `OPENAI_API_KEY`, `OPENAI_BASE_URL` | `openai/<model>` |
| Fireworks | `FIREWORKS_API_KEY` | `fireworks/<model>` |
| Ollama (local, free) | none | `ollama/qwen3` |

On Windows, read the key from your secret vault instead of typing it:

```powershell
$env:OPENROUTER_API_KEY = Get-Secret -Name OpenRouter -AsPlainText
```

See [Models](../guides/models.md) for pricing and reasoning options.

## Prepare the VM

Agents run in a VM of their own by default. Habitat starts it with QEMU and
your platform's hypervisor:

=== "Windows"

    Turn on Windows Hypervisor Platform once, in PowerShell as administrator,
    then restart:

    ```powershell
    Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All
    ```

    Install QEMU and open a new terminal:

    ```powershell
    winget install SoftwareFreedomConservancy.QEMU
    ```

=== "Linux"

    Install QEMU from your package manager. With KVM (`/dev/kvm`) it runs at
    full speed; add yourself to the `kvm` group if needed.

=== "macOS"

    ```bash
    brew install qemu
    ```

Check what your machine can do:

```bash
habitat bodies
```

The VM's Linux image is downloaded and verified on the first VM run. Until
the first image is published, build it on Linux or WSL with
`images/build.sh ~/.habitat/images/x86_64`.

You can skip the VM and run agents on your computer with `--body host`; see
[Bodies](../guides/bodies.md).

## Where Habitat keeps things

Everything lives in `~/.habitat`, or in `HABITAT_HOME` if set, or in
`--home DIR`. To experiment without touching your real agents:

```powershell
$env:HABITAT_HOME = "$HOME\habitat-test"
```

Next: [Quickstart](quickstart.md).
