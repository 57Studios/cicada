import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Mic, MicOff, Loader2, Info } from "lucide-react";

import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";

type Device = { id: string; name: string; kind: string };

type Status = {
  active: boolean;
  filtered_source: string | null;
  filtered_node_id: number | null;
  node_state: string | null;
  device: string | null;
  ns_core_pids: number[];
  engine_path: string;
  ns_core_path: string;
  engine_ok: boolean;
  ns_core_ok: boolean;
  last_error: string | null;
};

function prettyDevice(id: string | null): string {
  if (!id) return "—";
  // alsa_input.pci-0000_06_00.4.analog-stereo -> analog stereo
  if (id.includes(".")) {
    const tail = id.split(".").slice(-2).join(" ");
    return tail.replace(/-/g, " ");
  }
  return id;
}

function prettyState(state: string | null): string {
  switch (state) {
    case "running":
      return "processing";
    case "idle":
      return "standing by";
    case "suspended":
      return "waiting for a call";
    default:
      return "—";
  }
}

export default function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [devices, setDevices] = useState<Device[]>([]);
  const [deviceId, setDeviceId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const st = await invoke<Status>("engine_status");
      setStatus(st);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    (async () => {
      try {
        const [list, remembered, systemDefault] = await Promise.all([
          invoke<Device[]>("list_devices"),
          invoke<string | null>("last_device"),
          invoke<string | null>("default_device"),
        ]);
        const sources = list.filter((d) => d.kind === "source");
        setDevices(sources);
        // A device we remember beats the system default only if it still exists;
        // a freshly plugged mic should win over one that has been unplugged.
        const rememberedExists = remembered && sources.some((d) => d.id === remembered);
        const systemExists = systemDefault && sources.some((d) => d.id === systemDefault);
        setDeviceId(
          rememberedExists
            ? remembered
            : systemExists
              ? systemDefault
              : (sources[0]?.id ?? null),
        );
      } catch (e) {
        setError(String(e));
      }
      await refresh();
    })();

    const t = setInterval(refresh, 1500);
    return () => clearInterval(t);
  }, [refresh]);

  // Keep the picker honest about what is actually loaded.
  useEffect(() => {
    if (status?.active) {
      const match = devices.find(
        (d) => status.filtered_source?.toLowerCase().includes(d.name.toLowerCase()),
      );
      if (match) setDeviceId(match.id);
    }
  }, [status?.active, status?.filtered_source, devices]);

  const toggle = async (next: boolean) => {
    setBusy(true);
    setError(null);
    try {
      const st = await invoke<Status>("set_enabled", {
        enabled: next,
        device: deviceId,
      });
      setStatus(st);
      if (next && !st.active) {
        setError("The engine reported success but no filtered mic appeared.");
      }
    } catch (e) {
      setError(String(e));
      await refresh();
    } finally {
      setBusy(false);
    }
  };

  const live = status?.active ?? false;
  const selected = useMemo(
    () => devices.find((d) => d.id === deviceId) ?? null,
    [devices, deviceId],
  );

  return (
    <main className="min-h-screen bg-background p-5 text-foreground antialiased">
      <header className="mb-5 flex items-start justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">Cicada</h1>
          <p className="text-xs text-muted-foreground">
            DeepFilterNet3 noise suppression for your microphone
          </p>
        </div>
        <Badge variant={live ? "default" : "secondary"} className="mt-1 gap-1.5">
          <span
            className={`size-1.5 rounded-full ${live ? "bg-emerald-300" : "bg-muted-foreground/60"}`}
          />
          {live ? "Live" : "Off"}
        </Badge>
      </header>

      <Card>
        <CardHeader>
          <div className="flex items-start justify-between gap-4">
            <div className="space-y-1">
              <CardTitle className="flex items-center gap-2 text-base">
                {live ? (
                  <Mic className="size-4 text-emerald-500" />
                ) : (
                  <MicOff className="size-4 text-muted-foreground" />
                )}
                Noise suppression
              </CardTitle>
              <CardDescription>
                {live
                  ? `Listening to ${selected?.name ?? status?.device ?? "your microphone"}`
                  : "Enable to publish a cleaned-up microphone"}
              </CardDescription>
            </div>
            {busy ? (
              <Loader2 className="mt-1 size-5 animate-spin text-muted-foreground" />
            ) : (
              <Switch
                checked={live}
                onCheckedChange={toggle}
                disabled={busy}
                aria-label="Toggle noise suppression"
                className="mt-1"
              />
            )}
          </div>
        </CardHeader>

        <CardContent className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="device" className="text-xs text-muted-foreground">
              Input device
            </Label>
            <Select
              value={deviceId ?? undefined}
              onValueChange={(v) => setDeviceId(v)}
              disabled={busy}
            >
              <SelectTrigger id="device" className="w-full">
                <SelectValue placeholder="Choose a microphone" />
              </SelectTrigger>
              <SelectContent>
                {devices.map((d) => (
                  <SelectItem key={d.id} value={d.id}>
                    {d.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              Changing this while live reloads the filter. Pick{" "}
              <span className="font-medium text-foreground">
                {status?.filtered_source ?? "the suppressed microphone"}
              </span>{" "}
              in Meet or Discord once, by name.
            </p>
          </div>

          <Separator />

          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-xs">
            <dt className="text-muted-foreground">Suppressed mic</dt>
            <dd className="truncate font-medium">
              {live ? (status?.filtered_source ?? "—") : "not published"}
            </dd>
            <dt className="text-muted-foreground">State</dt>
            <dd className="font-medium">{prettyState(status?.node_state ?? null)}</dd>
            <dt className="text-muted-foreground">Engine</dt>
            <dd className="truncate font-medium">
              {status?.ns_core_pids.length ? (
                <>ns-core · pid {status.ns_core_pids.join(", ")}</>
              ) : status?.active ? (
                <>starts when a call listens</>
              ) : (
                <>—</>
              )}
            </dd>
            <dt className="text-muted-foreground">Added latency</dt>
            <dd className="font-medium">30 ms</dd>
          </dl>

          {error && (
            <div className="rounded-md border border-destructive/30 bg-destructive/10 p-2.5 text-[11px] leading-relaxed text-destructive">
              {error}
            </div>
          )}
        </CardContent>
      </Card>

      <footer className="mt-4 flex items-start gap-2 text-[11px] leading-relaxed text-muted-foreground">
        <Info className="mt-0.5 size-3.5 shrink-0" />
        <div className="space-y-1">
          <p>
            Audio never leaves this machine, and the model runs on the CPU: about
            5&nbsp;% of one core at 48&nbsp;kHz.
          </p>
          <p className="font-mono text-[10px] opacity-70">
            {prettyDevice(deviceId)} · {status?.engine_ok ? "engine ok" : "engine missing"} ·{" "}
            {status?.ns_core_ok ? "model ok" : "model missing"}
          </p>
        </div>
      </footer>
    </main>
  );
}
