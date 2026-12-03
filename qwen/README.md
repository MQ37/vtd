# Offline Qwen3-ASR backend (Linux x86-64, Vulkan)

Qwen accepts a free-form transcription context in the system turn. Use a llama.cpp build with the [Qwen transcription prompt fix](https://github.com/ggml-org/llama.cpp/releases/tag/b12864); an older build can echo context into the transcript. The supplied container has no runtime network access and serves only an owner-private Unix socket.

1. Download the [b12864 Vulkan archive](https://github.com/ggml-org/llama.cpp/releases/download/b12864/llama-b12864-bin-ubuntu-vulkan-x64.tar.gz) into a scratch build context as `llama.tar.gz`. Copy `qwen/Containerfile` there and build `podman build -t localhost/vtd-qwen:b12864 .` from that context. The build verifies the archive SHA-256; Debian dependencies are signed but not version-pinned.
2. Download these exact files from the [pinned GGUF snapshot](https://huggingface.co/ggml-org/Qwen3-ASR-1.7B-GGUF/tree/3b2c29585c2180452ccb14d3b6b58127f352400d) and check `sha256sum` before putting them in `~/.local/share/vtd/qwen/`:

   | File | SHA-256 |
   | --- | --- |
   | `Qwen3-ASR-1.7B-Q8_0.gguf` | `cd5f5ce9d7c9c03ff47d54d7f2726e63a39e61e3001640c5d08b6e4d3aed1e6d` |
   | `mmproj-Qwen3-ASR-1.7B-Q8_0.gguf` | `24eaf9a96fa94fe36ed0c1de68d44cccdb3f2229ee614e5b1b5bab951bc37883` |

3. Install `qwen/vtd-qwen.service` under `~/.config/systemd/user/`. Adjust the model path, Podman path, and render device if needed. The service assumes `/dev/dri/renderD128`, Vulkan device `Vulkan0`, and rootless Podman with `crun` support for `keep-groups`. Run `systemctl --user daemon-reload` and `systemctl --user start vtd-qwen.service`. If this fails, inspect the Qwen service log before switching.
4. Back up the existing `vtd.service` and pass any existing microphone and keyboard overrides to `vtd install --backend qwen`. This checks that the Qwen service starts before replacing the dictation unit. After checking dictation, you can stop and disable `vtd-phonon.service` if it was enabled separately. Keep its files for rollback.

To roll back, restore `vtd.service`, reload systemd, restart VTD, and stop `vtd-qwen.service`. If Phonon was previously enabled and you disabled it, re-enable it. The optional Whisper `--heavy` mode is unchanged.

For one-off files use `VTD_BACKEND=qwen vtd transcribe FILE`. Put your private background and vocabulary in `~/.config/vtd/qwen-prompt.txt`. It is read per recording and is not sent to any external service. For example: “This is software dictation. Quillon is our build tool. Ada Lovelace is a person’s name. Only transcribe spoken words.” Context can fix an ambiguous name or bias a real homophone incorrectly; test both before relying on it.
