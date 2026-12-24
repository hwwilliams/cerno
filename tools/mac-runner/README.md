# The Mac runner

Cerno's Mac jobs can run on the maintainer's MacBook in place of GitHub's Macs (D-166). Each job runs in a new macOS VM, which is deleted when the job ends. That way a job can't reach the MacBook's files, and it leaves nothing behind for the next job.

- `build-image.sh` makes the VM image, named `cerno-runner`. It runs `provision.sh` inside the VM to add what the jobs need.
- `run.sh` waits for a job and runs it in a new VM made from that image.
- `common.sh` holds what the two scripts share.

## What the MacBook needs

- macOS 26 or newer. The image runs macOS 26, and a VM can't run a newer macOS than the Mac it runs on. Softnet needs macOS 26 too.
- Enough room for the VM, which gets 4 cores and 8 GB of memory. `CERNO_RUNNER_CPUS` and `CERNO_RUNNER_MEMORY_MB` change that when `build-image.sh` runs.
- About 60 GB of free disk. The base image alone is 25 GB.
- Tart, Softnet and jq:
  ```sh
  brew install openai/tools/tart openai/tools/softnet jq
  ```
- Root rights for Softnet, which needs them to set up the VM's network. It drops them once the network is up.
  ```sh
  softnet=$(realpath "$(command -v softnet)")
  sudo chown root "$softnet"
  sudo chmod u+s "$softnet"
  ```

## The GitHub token

`run.sh` uses a token to see which jobs are waiting, and to register a runner for each job.

1. On GitHub, make a fine-grained personal access token under Settings › Developer settings. Give it access to `hwwilliams/cerno` only, with these permissions:
   - Administration: Read and write. GitHub asks for it to register a runner.
   - Actions: Read-only, to see the waiting jobs.
2. Give it an expiry date, and make a new one before that date.
3. Add it to the login keychain. The command asks for the token.
   ```sh
   security add-generic-password -a "$USER" -s cerno-mac-runner -w
   ```

The Administration permission can change the repo's settings, so the token stays in the keychain. `run.sh` never passes it into the VM. The VM gets a one-job registration, which GitHub removes when the job ends.

## Setting it up

1. Make the image. The first run downloads the 25 GB base image.
   ```sh
   tools/mac-runner/build-image.sh
   ```
2. Start the runner in a Terminal window, and leave it open.
   ```sh
   tools/mac-runner/run.sh
   ```
3. Send the Mac jobs to it. Under the repo's Settings › Secrets and variables › Actions › Variables, set `MAC_RUNNER` to `["self-hosted","cerno-mac"]`.
4. Start a run of the Mac workflow on `main` from the Actions tab, and check that it passes.

The jobs wait while `run.sh` isn't running or the MacBook is asleep. `run.sh` keeps the Mac awake while it runs, but a closed lid on battery still puts it to sleep, so keep the MacBook plugged in. GitHub cancels a job that waits for a runner for 24 hours.

To send the jobs back to GitHub's Macs, delete the `MAC_RUNNER` variable.

## Keeping it up to date

GitHub refuses a runner that's too far behind its newest release. Run `build-image.sh` again when the runner has a new release, about once a month. That also brings in the base image's updates.

## What keeps the MacBook safe

- The repo makes a pull request from a first-time contributor wait for the maintainer's approval before any workflow runs. A fork's pull request could otherwise add a workflow that runs its own code on the MacBook. Never approve a run from a fork that changes `.github/`.
- Each job gets a new VM, and nothing from the MacBook is shared into it.
- Softnet keeps the VM off the local network. The VM can still reach the internet, and the MacBook itself at the VM network's gateway address, which DHCP and DNS need.
- The jobs get a token that can only read the repo. Publishing a release happens on GitHub's Ubuntu runner.
