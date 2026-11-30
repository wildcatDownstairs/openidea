/**
 * Debug for an Xcode scheme: the run builds and installs the app as Run does, but launches it
 * suspended (`simctl launch --wait-for-debugger`); lldb-dap then attaches to the pid simctl
 * prints, and the app's console output stays in the run's console. A macOS app is only built;
 * lldb-dap then launches its executable, which the build's last line names (`macDebugLaunch`).
 */
import { executeAction } from "@/platform/actions";
import type { AttachableProcess, RunConfig } from "@/platform/ipc";
import { startRun } from "./store";

/** `simctl launch`'s first line, `<bundle id>: <pid>`. */
const LAUNCHED = /^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+: (\d+)$/;

export function launchedPid(line: string): number | null {
  const m = LAUNCHED.exec(line.trim());
  return m ? Number(m[1]) : null;
}

/** `ide_run::xcode::MAC_DEBUG_MARKER`: a macOS scheme's Debug build names the program to launch. */
const MAC_DEBUG_MARKER = "xcode-mac-debug: ";

export function macDebugLaunch(line: string): { program: string; args: string[] } | null {
  const text = line.trim();
  if (!text.startsWith(MAC_DEBUG_MARKER)) return null;
  try {
    const launch = JSON.parse(text.slice(MAC_DEBUG_MARKER.length));
    return typeof launch?.program === "string" && Array.isArray(launch.args) ? launch : null;
  } catch {
    return null;
  }
}

export async function debugXcodeApp(config: RunConfig, show?: boolean): Promise<void> {
  let runId: number | null = null;
  let pending: number | null = null;
  let attached = false;
  const attach = (pid: number) => {
    attached = true;
    const attachable: AttachableProcess = {
      pid,
      name: config.params?.scheme || config.name,
      commandLine: "",
      kind: "native",
      adapter: "lldb-dap",
      host: null,
      port: null,
    };
    void executeAction("debug.attach", { attachable, process: runId, runConfig: config, show });
  };
  const session = await startRun(config, undefined, undefined, {
    launch: { ...config, params: { ...config.params, waitForDebugger: "1" } },
    show,
    onLine: (line) => {
      const mac = attached ? null : macDebugLaunch(line);
      if (mac) {
        attached = true;
        // Foundation buffers a GUI app's stdout when it is not a terminal; Xcode sets this too.
        const program: RunConfig = {
          ...config,
          kind: "native",
          command: mac.program,
          args: mac.args,
          env: { NSUnbufferedIO: "YES", ...config.env },
          debugAdapter: "lldb-dap",
          params: {},
        };
        void executeAction("debug.startConfig", { config: program, origin: config, show });
        return;
      }
      const pid = attached || pending !== null ? null : launchedPid(line);
      if (pid === null) return;
      if (runId === null) pending = pid;
      else attach(pid);
    },
  });
  runId = session?.runId ?? null;
  if (runId !== null && pending !== null && !attached) attach(pending);
}
