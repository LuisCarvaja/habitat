# Installation

## Install

=== "Windows"

    In PowerShell:

    ```powershell
    irm https://habitat-ai-labs.github.io/habitat/install.ps1 | iex
    ```

    It installs Habitat in `%LOCALAPPDATA%\Programs\habitat`, adds it to
    your PATH, and installs QEMU with winget if it is missing.

=== "macOS"

    ```bash
    curl -fsSL https://habitat-ai-labs.github.io/habitat/install.sh | sh
    ```

    It installs Habitat in `~/.local/bin`, and QEMU with Homebrew if it is
    missing. VMs need an Intel Mac for now; on Apple silicon agents run on
    the host (`--body host`).

=== "Linux (x86-64)"

    ```bash
    curl -fsSL https://habitat-ai-labs.github.io/habitat/install.sh | sh
    ```

    It installs Habitat in `~/.local/bin` and says how to install QEMU.

Run the same command again to update. Every download is checked against the
release's `SHA256SUMS`. To pin a version, set `HABITAT_VERSION=v0.1.0` first.

Each release also has the archives, to install by hand: `habitat` (or
`habitat.exe`) and `habitat-guest`, the Linux program Habitat puts in every
VM, which goes next to `habitat` or in `../lib/habitat` from it.

### From source

You need [Rust](https://rustup.rs) and Git:

```bash
git clone https://github.com/habitat-ai-labs/habitat
cd habitat
cargo install --path crates/cli
rustup target add x86_64-unknown-linux-musl
cargo build --release -p habitat-guest --target x86_64-unknown-linux-musl
```

Without the guest build, VMs use the one in the downloaded image. Inside the
repository, `cargo run -q --` works in place of `habitat`.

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

    The installer sets up QEMU; to do it yourself, then open a new terminal:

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

The VM's Linux image is downloaded and verified on the first VM run. To
build your own instead, on Linux or WSL:
`sudo images/build.sh ~/.habitat/images/x86_64`.

You can skip the VM and run agents on your computer with `--body host`; see
[Bodies](../guides/bodies.md).

## Where Habitat keeps things

Everything lives in `~/.habitat`, or in `HABITAT_HOME` if set, or in
`--home DIR`. To experiment without touching your real agents:

```powershell
$env:HABITAT_HOME = "$HOME\habitat-test"
```

Next: [Quickstart](quickstart.md).
