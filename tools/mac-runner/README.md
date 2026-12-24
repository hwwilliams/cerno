# The Mac runner

Cerno's Mac jobs can run on the maintainer's MacBook in place of GitHub's Macs (D-166). Each job runs in a new macOS VM, which is deleted when the job ends. That way a job can't reach the MacBook's files, and it leaves nothing behind for the next job.

- `build-image.sh` makes the VM image, named `cerno-runner`. It runs `provision.sh` inside the VM to add what the jobs need.
- `run.sh` waits for a job and runs it in a new VM made from that image.
- `install-login-item.sh` makes `run.sh` start when you log in.
- `update.sh` brings the scripts up to date with Cerno's `main`.
- `update-softnet.sh` installs or upgrades Softnet and gives it its root rights.
- `common.sh` holds what the scripts share.

The runner can serve the maintainer's other repos too, as [Serving other repos](#serving-other-repos) says.

## What the MacBook needs

- macOS 26 or newer. The image runs macOS 26, and a VM can't run a newer macOS than the Mac it runs on. Softnet needs macOS 26 too.
- Enough room for the VM, which gets 4 cores and 6 GB of memory. `CERNO_RUNNER_CPUS` and `CERNO_RUNNER_MEMORY_MB` change that when `build-image.sh` runs, and later builds, `run.sh`'s included, keep the new size.
- About 60 GB of free disk. The base image alone is 25 GB.
- Tart and jq:
  ```sh
  brew install openai/tools/tart jq
  ```
- A copy of the scripts, kept apart from any Cerno checkout. This puts them in `~/cerno-mac-runner/tools/mac-runner`, and the commands below run from `~/cerno-mac-runner`:
  ```sh
  mkdir -p ~/cerno-mac-runner
  curl -fsSL https://codeload.github.com/hwwilliams/cerno/tar.gz/main |
      tar -xz -C ~/cerno-mac-runner --strip-components=1 cerno-main/tools/mac-runner
  ```
- Softnet, with root rights, which it needs to set up the VM's network. It drops them once the network is up. This script installs it, gives it those rights, and pins it in Homebrew. sudo asks for your password.
  ```sh
  tools/mac-runner/update-softnet.sh
  ```

## The GitHub token

`run.sh` uses a token to see which jobs are waiting, and to register a runner for each job.

1. On GitHub, make a fine-grained personal access token under Settings › Developer settings. Give it access to the repos `run.sh` serves and no others, with these permissions:
   - Administration: Read and write. GitHub asks for it to register a runner.
   - Actions: Read-only, to see the waiting jobs.
2. Give it an expiry date, and make a new one before that date.
3. Add it to the login keychain. The command asks for the token. With `-U`, the same command replaces the old token when you renew it.
   ```sh
   security add-generic-password -a "$USER" -s cerno-mac-runner -U -w
   ```
4. `run.sh` reads the token from the keychain for each request, so a renewal needs no restart. It shows a notification each day from 14 days before the token expires, and when GitHub refuses the token.

The Administration permission can change the repo's settings, so the token stays in the keychain. `run.sh` never passes it into the VM. The VM gets a one-job registration, which GitHub removes when the job ends.

## Setting it up

1. Make the image. The first run downloads the 25 GB base image.
   ```sh
   tools/mac-runner/build-image.sh
   ```
2. Start the runner. Either install it as a login item, as [Starting at login](#starting-at-login) says, or run it in a Terminal window and leave the window open.
   ```sh
   tools/mac-runner/run.sh
   ```
3. Check the repo's Settings › Actions › General. Under the approval for fork pull request workflows, **Require approval for all external contributors** has to be picked. [What keeps the MacBook safe](#what-keeps-the-macbook-safe) says why.
4. Send the Mac jobs to it. Under the repo's Settings › Secrets and variables › Actions › Variables, set `MAC_RUNNER` to `["self-hosted","cerno-mac"]`.
5. Start a run of the Mac workflow on `main` from the Actions tab, and check that it passes.

The Mac workflow's runs go to the MacBook, and so do the Release workflow's Mac builds. That includes the builds for a pull request that changes the packaging or the logo, which run with or without the `mac` label. The jobs wait while `run.sh` isn't running or the MacBook is asleep. `run.sh` keeps the Mac awake while it runs, but a closed lid on battery still puts it to sleep, so keep the MacBook plugged in. GitHub cancels a job that waits for a runner for 24 hours.

To send the jobs back to GitHub's Macs, delete the `MAC_RUNNER` variable.

## Starting at login

`install-login-item.sh` makes macOS start `run.sh` when you log in, through a launchd agent. The agent starts `run.sh` again a minute after it fails, for example while the image or the token is missing, and writes its output to `~/Library/Logs/cerno-mac-runner.log`. Run it from the copy of the scripts you keep on the MacBook, because the agent runs the `run.sh` next to it.

```sh
tools/mac-runner/install-login-item.sh
```

Run it again after moving that folder. `update.sh` runs it after updating the scripts. `install-login-item.sh --uninstall` stops `run.sh` and removes the login item. Stopping `run.sh` this way deletes its VM and its runner, as Ctrl+C does.

The token needs the login keychain unlocked, so `run.sh` starts only once you're logged in. Use the login item or a Terminal window, not both. A second copy of `run.sh` stops at once, and says which process is running already. When that copy is the login item's, it stays stopped until you log in again or run `install-login-item.sh` again.

## Serving other repos

`run.sh` serves the repos listed in `~/.config/mac-runner/repos`, one `owner/name` a line. A `#` starts a comment. The first start makes the file with `hwwilliams/cerno` in it.

```
hwwilliams/cerno
hwwilliams/captare
```

`run.sh` reads the file again before each look for jobs, so a change takes effect without a restart. To add a repo:

1. Add it to the file.
2. On GitHub, add it to the token's repos, with the same two permissions.
3. In the repo's Settings › Actions › General, pick **Require approval for all external contributors**. `run.sh` checks this before each runner it registers, and skips a repo without it. It says so in its output once, and says too when GitHub didn't give the setting, as when the token doesn't cover the repo. Only public repos have been tried.
4. Name the runner's labels in the repo's workflows, as `runs-on: [self-hosted, cerno-mac]`.

A fork starts with Actions turned off, so turn them on in its Settings › Actions first. Runs in the original repo never reach the runner, because the runner is registered to the fork.

The image holds what Cerno's jobs need, and the tools captare's jobs need on top: `tesseract` and `librsvg`. A repo whose jobs need more tools gets them in `provision.sh`. Then run `update.sh` and `build-image.sh` on the MacBook, so the image has them before the next job.

## Keeping it up to date

- **The image:** GitHub refuses a runner that's too far behind its newest release. Between jobs, `run.sh` checks once a day for a new release of the runner, and builds the image again when there is one, or when the image is 30 days old. That also brings in the base image's updates and new Homebrew packages. Jobs wait while it builds. The build writes to `~/Library/Logs/cerno-mac-runner-build.log`. A build that fails, or takes over 3 hours, leaves the old image, and `run.sh` tries again the next day. Only one build runs at a time, so `build-image.sh` run by hand stops at once while `run.sh` is building.
- **Softnet:** `brew upgrade` would install a new Softnet without its root rights, so `update-softnet.sh` pins it. To upgrade it, run `update-softnet.sh` again, which asks for your password once.
- **The scripts:** after a change to them is merged, run `update.sh`. Once no job or image build is running, it copies `tools/mac-runner` from `main` into this folder, removes the scripts `main` no longer has, and restarts the login item. `run.sh` never updates itself, because whatever is merged to `main` would then run on the MacBook outside the VM.
  ```sh
  tools/mac-runner/update.sh
  ```

`run.sh` shows a macOS notification when it needs you, and writes the same line to its log:
- GitHub refuses the token, or it expires within 14 days, or it can't be read from the keychain.
- Softnet isn't installed or has lost its root rights, so no VM can start.
- A build of the image failed or took over 3 hours.

## What keeps the MacBook safe

- Each repo the runner serves makes a pull request from any outside contributor wait for the maintainer's approval before its workflows run. A pull request runs the workflow files from its own branch. A fork could otherwise change a workflow to run its own code on the MacBook, even when its author has had pull requests merged before. `run.sh` registers no runner in a repo without this setting. Approving a fork's run lets its code run on the MacBook, so read what it changes first, `.github/` above all.
- Each job gets a new VM, and nothing from the MacBook is shared into it.
- Softnet keeps the VM off the local network. The VM can still reach the internet, and the MacBook itself at the VM network's gateway address, which DHCP and DNS need.
- Cerno's jobs get a token that can only read the repo, and Cerno publishes its releases from GitHub's Ubuntu runner. Another repo's workflows set their own token rights, so read them before adding the repo.
