import { displayName, resolveSource } from "../lib/model";
import { useAppState } from "../lib/store";
import { GearIcon, Logo, TransportIcon } from "./Icons";

export function TopBar({ onOpenSettings }: { onOpenSettings: () => void }) {
  const { settings, devices, backend } = useAppState();
  const source = resolveSource(settings, devices);

  return (
    <header className="topbar">
      <div className="brand">
        <Logo size={30} />
        <div className="brand-text">
          <span className="brand-name">Unison</span>
          <span className="brand-tag">One PC, every headphone, one moment</span>
        </div>
      </div>

      <div className="topbar-right">
        {backend?.simulated ? (
          <span className="demo-badge" title="No real audio hardware is used">
            Demo mode
          </span>
        ) : null}
        <button type="button" className="source-pill" onClick={onOpenSettings} title="Change the capture source">
          <span className="source-pill-label">Capturing</span>
          {source ? (
            <>
              <TransportIcon transport={source.transport} size={15} />
              <span className="source-pill-name">{displayName(source)}</span>
              {settings.source.kind === "defaultOutput" ? <span className="source-pill-note">default output</span> : null}
            </>
          ) : (
            <span className="source-pill-name">No source</span>
          )}
        </button>
        <button type="button" className="icon-button" aria-label="Settings" onClick={onOpenSettings}>
          <GearIcon size={18} />
        </button>
      </div>
    </header>
  );
}
