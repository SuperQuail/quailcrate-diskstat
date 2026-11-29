import { useCallback, useEffect, useRef, useState } from 'react';
import { EMPTY_STATE } from './empty';
import { localizeReport } from './utils/reportLocale';
import { DEV_SAMPLE_STATE, sample, sampleClean, sampleExplorer } from './sample';
import type { Actions, HostTheme, PageState, Send } from './types';

export function applyHostTheme(theme?: Partial<HostTheme> | null) {
  if (!theme) return;
  const root = document.documentElement;
  const names = {
    background: 'bg',
    surface: 'surface',
    sidebar: 'sidebar',
    border: 'border',
    text: 'text',
    secondary: 'secondary',
    accent: 'accent',
    onAccent: 'on-accent',
    warning: 'warning',
    warningBg: 'warning-bg',
    selected: 'selected',
    hover: 'hover',
  } as const;
  for (const [key, variable] of Object.entries(names)) {
    const value = theme[key as keyof typeof names];
    if (value) root.style.setProperty('--' + variable, value);
  }
  if (/^#[0-9a-f]{6}$/i.test(theme.accent || ''))
    root.style.setProperty(
      '--accent-rgb',
      theme
        .accent!.slice(1)
        .match(/../g)!
        .map((n) => parseInt(n, 16))
        .join(', '),
    );
  root.dataset.theme = theme.isDark === false ? 'light' : 'dark';
}

function merge(s: Partial<PageState> | null): PageState {
  return localizeReport({
    ...EMPTY_STATE,
    ...s,
    scan: { ...EMPTY_STATE.scan, ...s?.scan },
    panorama: { ...EMPTY_STATE.panorama, ...s?.panorama },
    explorer: { ...EMPTY_STATE.explorer, ...s?.explorer },
    smartClean: { ...EMPTY_STATE.smartClean, ...s?.smartClean },
  });
}
export function useBridge() {
  const host = window.quailcrate;
  const [state, setState] = useState<PageState>(() =>
    host ? merge(host.getState()) : DEV_SAMPLE_STATE,
  );
  const [error, setError] = useState('');
  const pending = useRef(0);
  useEffect(() => {
    if (!host) {
      const media = matchMedia('(prefers-color-scheme: dark)');
      const apply = () => {
        document.documentElement.dataset.theme = media.matches ? 'dark' : 'light';
      };
      apply();
      media.addEventListener('change', apply);
      return () => {
        media.removeEventListener('change', apply);
        clearTimeout(pending.current);
      };
    }
    applyHostTheme(host.getTheme());
    const off = host.onState(({ state }) => setState(merge(state)));
    const offTheme = host.onTheme(applyHostTheme);
    setState(merge(host.getState()));
    return () => {
      off();
      offTheme();
    };
  }, [host]);
  const send: Send = useCallback(
    async (op, args) => {
      try {
        if (host) {
          const rev = host.getRevision();
          try {
            const reply = await host.send(op, args);
            return reply.value?.accepted === true;
          } catch (e) {
            if (
              op === 'scan.cancel' &&
              rev !== host.getRevision() &&
              host.getState()?.phase === 'scanning'
            )
              return (await host.send(op, args)).value?.accepted !== false;
            throw e;
          }
        }
        switch (op) {
          case 'scan.start':
          case 'scan.pickFolder': {
            const path = 'path' in args ? args.path : 'D:\\Projects';
            clearTimeout(pending.current);
            setState((s) => ({
              ...s,
              phase: 'scanning',
              lastNotice: null,
              scan: {
                ...s.scan,
                targetPath: path,
                generation: s.scan.generation + 1,
                scannedFiles: 0,
                scannedAlloc: 0,
              },
            }));
            pending.current = window.setTimeout(
              () => setState((s) => sample(path, s.scan.generation)),
              850,
            );
            break;
          }
          case 'scan.cancel':
            clearTimeout(pending.current);
            setState((s) => ({ ...s, phase: 'idle' }));
            break;
          case 'explore.navigate':
            setState((s) => ({
              ...s,
              explorer: sampleExplorer(s, (args as Actions['explore.navigate']).nodeId),
            }));
            break;
          case 'items.trashBatch': {
            const { items, permanent } = args as Actions['items.trashBatch'];
            const selected = items.map((i) => ({
              ...i,
              name: i.path,
              bytes: i.expectBytes,
            }));
            setState((s) => ({ ...s, scan: { ...s.scan, busyCleaning: true } }));
            pending.current = window.setTimeout(
              () => setState((s) => sampleClean(s, selected, permanent)),
              400,
            );
            break;
          }
          case 'item.reveal':
            setError((args as Actions['item.reveal']).path);
            break;
        }
        return true;
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        return false;
      }
    },
    [host],
  );
  return { state, send, error, setError, host };
}
