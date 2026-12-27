// Follows a release build in the owner's VMPal VM, for the route job of workflows/publish.yml.
//
//   claim   waits for a VM to take the build. Outputs `recipient`, the VM's one-time age key for the signing values.
//   build   waits for the build to end.
//
// Outputs `mac`: "vmpal" once the build belongs to the VM, and a failure is then final. "hosted" when no VM takes it
// or the VM breaks; with REQUIRE_VMPAL=true that fails the job instead.
import { appendFileSync } from "node:fs";

const { env } = process;
const PICKUP_SECONDS = 120;
const CONTEXT = `vmpal/${env.GITHUB_RUN_ID}/${env.GITHUB_RUN_ATTEMPT}`;
// Always on the workflow's own commit, also when it releases an older tag.
const STATUSES = `${env.GITHUB_API_URL}/repos/${env.GITHUB_REPOSITORY}/commits/${env.GITHUB_SHA}/statuses?per_page=100`;
const RECIPIENT = /^age1[02-9ac-hj-np-z]{58}$/;

const sleep = (seconds) => new Promise((resolve) => setTimeout(resolve, seconds * 1000));
const setOutput = (name, value) => appendFileSync(env.GITHUB_OUTPUT, `${name}=${value}\n`);

// GitHub lists the newest status first. Undefined when there is none or GitHub does not answer.
async function readStatus() {
  try {
    const response = await fetch(STATUSES, {
      headers: {
        Accept: "application/vnd.github+json",
        Authorization: `Bearer ${env.GITHUB_TOKEN}`,
        "X-GitHub-Api-Version": "2026-03-10",
      },
      signal: AbortSignal.timeout(10_000),
    });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const statuses = await response.json();
    return statuses.find(({ context, creator }) => context === CONTEXT && String(creator?.id) === env.OWNER_ID);
  } catch (error) {
    console.log(`Could not read the commit statuses: ${error.message}`);
    return undefined;
  }
}

// The first status that isAwaited accepts or that ends the build early. Undefined after the deadline.
async function waitFor(isAwaited, seconds, interval) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    // Taken before the request, so a status is always read once more after the deadline.
    const readAt = Date.now();
    const status = await readStatus();
    if (status && (status.state === "error" || status.state === "failure" || isAwaited(status))) return status;
    if (readAt >= deadline) return undefined;
    await sleep(interval);
  }
}

function useHostedMac(reason) {
  if (env.REQUIRE_VMPAL === "true") throw new Error(`${reason} This run may not use a hosted Mac.`);
  console.log(`::notice title=Hosted Mac::${reason}`);
  setOutput("mac", "hosted");
}

function endEarly(state) {
  if (state === "error") return useHostedMac("VMPal could not run the build.");
  setOutput("mac", "vmpal");
  throw new Error("The Mac build failed. Its log is on the VMPal Mac.");
}

async function claim() {
  const isClaim = ({ state, description }) => state === "pending" && RECIPIENT.test(description);
  const status = await waitFor(isClaim, PICKUP_SECONDS, 5);
  if (!status) return useHostedMac("No VM took the build.");
  if (status.state !== "pending") return endEarly(status.state);
  setOutput("recipient", status.description);
  console.log("::notice title=VMPal::A VM took the Mac build.");
}

async function build() {
  setOutput("mac", "vmpal");
  const status = await waitFor(({ state }) => state === "success", Number(env.BUILD_MINUTES) * 60, 15);
  if (!status) throw new Error(`The Mac build gave no result in ${env.BUILD_MINUTES} minutes.`);
  if (status.state !== "success") endEarly(status.state);
}

const phase = { claim, build }[process.argv[2]];
phase().catch((error) => {
  console.log(`::error::${error.message}`);
  process.exitCode = 1;
});
