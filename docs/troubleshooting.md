# Troubleshooting

| Message | What to do |
| --- | --- |
| `agent ... not found` | Check `HABITAT_HOME`; the message says where Habitat looked. `habitat list` shows what is there |
| `QEMU not found` | Install QEMU and open a new terminal, or run with `--body host` |
| `the VM did not start` | Read `vm-qemu.log` and `vm-console.log` in the agent's folder; run `habitat bodies` |
| `inside the VM: ...` | A command could not run inside the VM; the agent sees this error and can adapt |
| A missing key, such as `OPENROUTER_API_KEY` | Set it in this terminal; variables are not kept between terminals |
| No mind | `habitat set NAME --mind provider/model` |
| `wrong passphrase or key` | Nothing changed on disk; try again with the right one |
| It is asleep | `habitat wake NAME` |
| `not allowed: ... permission` | Grant it with `habitat grant`, or run in a VM |

Still stuck? [Open an issue](https://github.com/habitat-ai-labs/habitat/issues)
with the command, its output and `habitat --version`.
