import * as React from "react";
import { flushSync } from "react-dom";
import type {
  HuntOverlayEntry,
  HuntOverlaySection,
  HuntOverlayState,
} from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import { huntOverlayMetricLabels } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import type { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { LedgerDecimal } from "@ghost-stream/domain/bet-money.ts";
import { BonusHuntFormat } from "@ghost-stream/domain/display/bonus-hunt-format.ts";
import { LedgerCurrency } from "@ghost-stream/domain/display/ledger-currency.ts";
import { formatLedgerAmount } from "@ghost-stream/domain/display/ledger-format.ts";

type OverlayAppearance = React.CSSProperties & {
  "--overlay-background": string;
  "--overlay-panel": string;
  "--overlay-text": string;
  "--overlay-muted": string;
  "--overlay-accent": string;
  "--overlay-badge-background": string;
  "--overlay-badge-border": string;
  "--overlay-text-scale": number;
};
type GameCardProps = {
  label: string;
  entry: HuntOverlayEntry | null;
  value: string;
  detail?: string;
};
type GameArtProps = { entry: HuntOverlayEntry };
type OverlayViewProps = { state: HuntOverlayState; emptyMessage?: string };
type OverlaySectionProps = { section: HuntOverlaySection; settings: HuntOverlaySettings };
type GameBadgeProps = { badge: HuntOverlayEntry["badge"] };
type GameRowProps = {
  entry: HuntOverlayEntry;
  settings: HuntOverlaySettings;
  currentEntryId: string | null;
};
type ScrollingRowsProps = { entries: readonly HuntOverlayEntry[]; settings: HuntOverlaySettings };
type GamesSectionProps = {
  section: Extract<HuntOverlaySection, { kind: "games" }>;
  settings: HuntOverlaySettings;
};
const gameRowHeight = 56;
const lineupScrollDuration = 3000;

function colorWithOpacity(color: string, opacity: number): string {
  return `rgba(${Number.parseInt(color.slice(1, 3), 16)},${Number.parseInt(color.slice(3, 5), 16)},${Number.parseInt(color.slice(5, 7), 16)},${opacity})`;
}
function nativeAmount(value: string, entry: HuntOverlayEntry): string {
  return `${LedgerCurrency.format(value, entry.currency, Math.max(2, new LedgerDecimal(value).decimalPlaces()))} ${entry.currency}`;
}
function GameArt({ entry }: GameArtProps) {
  const [failed, setFailed] = React.useState<string | null>(null);
  return (
    <span className="obs-art">
      {entry.imageUrl && entry.imageUrl !== failed ? (
        <img
          src={entry.imageUrl}
          alt=""
          referrerPolicy="no-referrer"
          onError={() => setFailed(entry.imageUrl)}
        />
      ) : (
        <span aria-hidden="true">{entry.title.slice(0, 1)}</span>
      )}
    </span>
  );
}
function GameBadge({ badge }: GameBadgeProps) {
  if (badge.kind === "none") return null;
  return (
    <span className="obs-badge">
      {badge.kind === "custom" ? badge.label : badge.kind === "super" ? "Super" : "5 scatter"}
    </span>
  );
}
function GameCard({ label, entry, value, detail }: GameCardProps) {
  return (
    <div className="obs-game-card" aria-label={label}>
      {entry && <GameArt entry={entry} />}
      <div className="obs-game-copy">
        <div className="obs-eyebrow">{label}</div>
        <div className="obs-game-line">
          <div className="obs-game-name">{entry?.title ?? value}</div>
          {entry && <GameBadge badge={entry.badge} />}
        </div>
        {entry && <div className="obs-game-value">{value}</div>}
        {entry && <div className="obs-subtle">Bet {nativeAmount(entry.stake, entry)}</div>}
        {detail && <div className="obs-next">{detail}</div>}
      </div>
    </div>
  );
}

function GameRow({ entry, settings, currentEntryId }: GameRowProps) {
  const current = entry.id === currentEntryId;
  return (
    <tr
      className={current ? "obs-current" : ""}
      aria-current={current ? "step" : undefined}
      style={{ height: gameRowHeight }}
    >
      <td>{entry.position}</td>
      <td>
        <div className="obs-game-line">
          <span className="obs-table-name">{entry.title}</span>
          <GameBadge badge={entry.badge} />
        </div>
      </td>
      <td>
        <span
          style={{
            fontSize: `${24 * Math.min(settings.textScale, 15 / nativeAmount(entry.stake, entry).length)}px`,
          }}
        >
          {nativeAmount(entry.stake, entry)}
        </span>
      </td>
      <td>
        {entry.result.kind === "opened" ? (
          <>
            <span
              style={{
                fontSize: `${24 * Math.min(settings.textScale, 15 / nativeAmount(entry.result.payout, entry).length)}px`,
              }}
            >
              {nativeAmount(entry.result.payout, entry)}
            </span>
            <small>{BonusHuntFormat.multiplier(entry.result.multiplier)}</small>
          </>
        ) : (
          "—"
        )}
      </td>
    </tr>
  );
}

function ScrollingRows({ entries, settings }: ScrollingRowsProps) {
  const body = React.useRef<HTMLTableSectionElement>(null);
  const [index, setIndex] = React.useState(() => Math.max(0, entries.length - settings.rowCount));
  React.useEffect(() => {
    const element = body.current;
    if (!element) return;
    let offset = 0;
    let previous = performance.now();
    let active = true;
    let frame = 0;
    const advance = (now: number) => {
      if (!active) return;
      offset += (Math.max(0, Math.min(now - previous, 100)) * gameRowHeight) / lineupScrollDuration;
      previous = now;
      if (offset >= gameRowHeight) {
        const rows = Math.floor(offset / gameRowHeight);
        offset %= gameRowHeight;
        // Rebase the bounded row window and its transform in the same frame. React renders only at row boundaries.
        flushSync(() => setIndex((current) => (current + rows) % entries.length));
      }
      if (!active || !element.isConnected) return;
      element.style.setProperty("--overlay-scroll-offset", `${-offset}px`);
      frame = window.requestAnimationFrame(advance);
    };
    frame = window.requestAnimationFrame(advance);
    return () => {
      active = false;
      window.cancelAnimationFrame(frame);
    };
  }, [entries.length]);
  const rows: HuntOverlayEntry[] = [];
  for (let offset = 0; offset <= settings.rowCount; offset += 1) {
    const entry = entries[(index + offset) % entries.length];
    if (entry) rows.push(entry);
  }
  return (
    <tbody
      ref={body}
      className="obs-game-body obs-scrolling-body"
      style={{ height: settings.rowCount * gameRowHeight }}
    >
      {rows.map((entry) => (
        <GameRow key={entry.id} entry={entry} settings={settings} currentEntryId={null} />
      ))}
    </tbody>
  );
}

function OverlayGames({ section, settings }: GamesSectionProps) {
  const scrolling =
    section.scroll.kind !== "fixed" && section.scroll.entries.length > settings.rowCount
      ? section.scroll.entries
      : null;
  return (
    <div className="obs-panel obs-games">
      <table aria-label="Bonus hunt games">
        <thead>
          <tr>
            <th scope="col">#</th>
            <th scope="col">Game</th>
            <th scope="col">Bet size</th>
            <th scope="col">Payout</th>
          </tr>
        </thead>
        {scrolling ? (
          <ScrollingRows
            key={`${section.scroll.kind}:${scrolling.length}:${settings.rowCount}`}
            entries={scrolling}
            settings={settings}
          />
        ) : (
          <tbody className="obs-game-body" style={{ height: settings.rowCount * gameRowHeight }}>
            {section.rows.map((entry) => (
              <GameRow
                key={entry.id}
                entry={entry}
                settings={settings}
                currentEntryId={section.currentEntryId}
              />
            ))}
            {!section.rows.length && (
              <tr className="obs-empty-row">
                <td colSpan={4}>Add games to your hunt to fill the opening queue.</td>
              </tr>
            )}
          </tbody>
        )}
      </table>
      <div className="obs-window">
        {!section.total
          ? "0 bonuses"
          : scrolling
            ? `${section.total} bonuses · ${section.scroll.kind === "results" ? "results" : "collecting"}`
            : `${section.offset + 1}–${section.offset + section.rows.length} of ${section.total} bonuses`}
      </div>
    </div>
  );
}

function OverlaySection({ section, settings }: OverlaySectionProps) {
  switch (section.kind) {
    case "opening": {
      const focus = section.focus;
      return (
        <div className="obs-panel obs-focus">
          <GameCard
            label="Current game"
            entry={focus.kind === "opening" ? focus.current : null}
            value={
              focus.kind === "opening"
                ? focus.current.result.kind === "opened" && !focus.next
                  ? "All bonuses opened"
                  : "Opening bonus"
                : focus.kind === "completed"
                  ? "Hunt complete"
                  : focus.kind === "archived"
                    ? "Hunt archived"
                    : "Collecting bonuses"
            }
            detail={
              focus.kind === "opening"
                ? focus.next
                  ? `Next · ${focus.next.title} · ${nativeAmount(focus.next.stake, focus.next)}`
                  : focus.current.result.kind === "opened"
                    ? "All payouts recorded"
                    : "Last bonus in the opening queue"
                : ""
            }
          />
        </div>
      );
    }
    case "previous-result":
      return (
        <div className="obs-panel obs-focus">
          <GameCard
            label="Previous win"
            entry={section.entry}
            value={
              section.entry
                ? `${nativeAmount(section.entry.result.payout, section.entry)} · ${BonusHuntFormat.multiplier(section.entry.result.multiplier)}`
                : "Waiting for a result"
            }
          />
        </div>
      );
    case "highlights":
      return (
        <div className="obs-panel obs-highlights">
          <GameCard
            label="Best win"
            entry={section.bestWin?.entry ?? null}
            value={
              section.bestWin
                ? `${BonusHuntFormat.money(section.bestWin.amount, section.bestWin.currency)} ${section.bestWin.currency}`
                : "—"
            }
          />
          <GameCard
            label="Best multiplier"
            entry={section.bestMultiplier}
            value={
              section.bestMultiplier
                ? BonusHuntFormat.multiplier(section.bestMultiplier.result.multiplier)
                : "—"
            }
          />
        </div>
      );
    case "games":
      return <OverlayGames section={section} settings={settings} />;
  }
}

/** Shared source and private preview renderer; natural board height scales into the OBS viewport. */
export function HuntOverlayView({ state, emptyMessage }: OverlayViewProps) {
  const frame = React.useRef<HTMLDivElement>(null);
  const board = React.useRef<HTMLDivElement>(null);
  const [fit, setFit] = React.useState({ scale: 1, left: 0 });
  React.useLayoutEffect(() => {
    if (state.display.kind === "empty") return;
    const parent = frame.current;
    const content = board.current;
    if (!parent || !content) return;
    const measure = () => {
      const scale = Math.min(
        parent.clientWidth / 1200,
        parent.clientHeight / Math.max(1, content.offsetHeight),
      );
      const left = Math.max(0, (parent.clientWidth - 1200 * scale) / 2);
      setFit((previous) =>
        previous.scale === scale && previous.left === left ? previous : { scale, left },
      );
    };
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    observer.observe(content);
    measure();
    return () => observer.disconnect();
  }, [state.display.kind]);
  const settings = state.settings;
  const huntKey = state.display.kind === "hunt" ? state.display.huntId : "empty";
  const appearance: OverlayAppearance = {
    "--overlay-background": colorWithOpacity(settings.colors.background, settings.opacity),
    "--overlay-panel": colorWithOpacity(settings.colors.panel, settings.opacity),
    "--overlay-text": settings.colors.text,
    "--overlay-muted": settings.colors.muted,
    "--overlay-accent": settings.colors.accent,
    "--overlay-badge-background": colorWithOpacity(settings.colors.accent, 0.12),
    "--overlay-badge-border": colorWithOpacity(settings.colors.accent, 0.55),
    "--overlay-text-scale": settings.textScale,
  };
  return (
    <div
      className="obs-stage"
      ref={frame}
      style={appearance}
      aria-label="Bonus hunt stream overlay"
    >
      {state.display.kind === "empty" ? (
        emptyMessage && <p className="obs-empty-source">{emptyMessage}</p>
      ) : (
        <div
          className="obs-board"
          ref={board}
          style={{ transform: `scale(${fit.scale})`, left: fit.left }}
        >
          {!!state.display.metrics.length && (
            <dl className="obs-panel obs-metrics">
              {state.display.metrics.map(({ key, value }) => {
                const text =
                  value.kind === "money"
                    ? BonusHuntFormat.money(value.value, value.currency)
                    : value.kind === "multiplier"
                      ? BonusHuntFormat.multiplier(value.value)
                      : value.kind === "count"
                        ? String(value.value)
                        : value.kind === "estimate-count"
                          ? formatLedgerAmount(value.value, 0)
                          : "—";
                return (
                  <div className="obs-metric" key={key}>
                    <dt>{huntOverlayMetricLabels[key]}</dt>
                    <dd
                      style={{
                        fontSize: `${30 * Math.min(settings.textScale, 16 / text.length)}px`,
                      }}
                    >
                      {text}
                    </dd>
                  </div>
                );
              })}
            </dl>
          )}
          {!!state.display.missingCurrencies.length && (
            <div className="obs-rates">
              Missing {state.display.missingCurrencies.join(", ")} rates · combined amounts
              unavailable
            </div>
          )}
          <div className="obs-sections">
            {state.display.sections.map((section) => (
              <OverlaySection
                key={`${huntKey}:${section.kind}`}
                section={section}
                settings={settings}
              />
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
