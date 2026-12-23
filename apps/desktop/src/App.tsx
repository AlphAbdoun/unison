import { useState } from "react";
import { Alignment } from "./components/Alignment";
import { Banner } from "./components/Banner";
import { CalibrationDialog } from "./components/CalibrationDialog";
import { Hero } from "./components/Hero";
import { RefreshIcon } from "./components/Icons";
import { OutputCard } from "./components/OutputCard";
import { SettingsDialog } from "./components/SettingsDialog";
import { TopBar } from "./components/TopBar";
import { displayName, outputViews, resolveSource } from "./lib/model";
import { AppProvider, useActions, useAppState } from "./lib/store";

function Shell() {
  const { ready, settings, devices, status, error } = useAppState();
  const { dismissError } = useActions();
  const [settingsOpen, setSettingsOpen] = useState(false);
  const views = outputViews(devices, settings, status);
  const source = resolveSource(settings, devices);
  const sourceIsReal = source !== null && source.transport !== "virtual";
  const [hintDismissed, setHintDismissed] = useState(false);

  return (
    <div className="app" data-ready={ready}>
      <TopBar onOpenSettings={() => setSettingsOpen(true)} />
      <main className="content">
        {error ? (
          <Banner tone="bad" onDismiss={dismissError}>
            {error}
          </Banner>
        ) : null}
        {status.problem ? <Banner tone="warn">{status.problem}</Banner> : null}
        {sourceIsReal && settings.running && !hintDismissed ? (
          <Banner tone="info" onDismiss={() => setHintDismissed(true)}>
            Unison is capturing {displayName(source)}, which still plays the sound without delay. For a clean result, make a
            virtual cable such as VB-CABLE the Windows default output.{" "}
            <button type="button" className="link" onClick={() => setSettingsOpen(true)}>
              Change source
            </button>
          </Banner>
        ) : null}

        <Hero />
        <Alignment />

        <section className="outputs">
          <header className="section-head">
            <h2>Outputs</h2>
            <span className="muted small">Wired, USB and Bluetooth outputs can be mixed freely.</span>
          </header>
          <div className="output-grid">
            {views.map((view) => (
              <OutputCard key={view.device.id} view={view} />
            ))}
          </div>
          {views.length === 0 && ready ? (
            <p className="muted empty-outputs">
              <RefreshIcon size={16} /> No outputs found. Connect headphones and they appear here automatically.
            </p>
          ) : null}
        </section>
      </main>

      {settingsOpen ? <SettingsDialog onClose={() => setSettingsOpen(false)} /> : null}
      <CalibrationDialog />
    </div>
  );
}

export function App() {
  return (
    <AppProvider>
      <Shell />
    </AppProvider>
  );
}
