export type Mode = 'emptyChildren' | 'removeFile' | 'removeDir';
export type View = 'smart' | 'large' | 'dev' | 'explore';
export interface Drive {
  id: string;
  root: string;
  label: string;
  bus: string;
  total: number;
  used: number;
  free: number;
  scanned: boolean;
}
export interface Entry {
  nodeId: number;
  path: string;
  bytes: number;
  protected?: boolean;
}
export interface SelectedTarget extends Entry {
  name: string;
  mode: Mode;
}
export interface CleanItem extends SelectedTarget {
  id: string;
  ageDays: number;
  appRunning: boolean;
}
export interface Group {
  id: string;
  title: string;
  desc: string;
  tier: 'safe' | 'review';
  totalBytes: number;
  itemCount?: number;
  items: CleanItem[];
}
export interface LargeFile extends Entry {
  name: string;
  category: string;
  tag?: string | null;
  ageDays: number;
}
export interface DevItem extends Entry {
  id: string;
  tier: Group['tier'];
  project: string;
  kind: string;
  tag: string;
  mode: Mode;
  ageDays: number;
  appRunning?: boolean;
}
export interface DirectoryChild extends Entry {
  name: string;
  pct: number;
  isDir: boolean;
  hasChildren: boolean;
  color: string;
  mode: Mode;
  expectBytes: number;
}
export interface Slice {
  nodeId: number | null;
  parentId: number;
  depth: number;
  name: string;
  bytes: number;
  color: string;
  isDir: boolean;
}
export interface Tile {
  nodeId: number | null;
  isDir: boolean;
  name: string;
  x: number;
  y: number;
  w: number;
  h: number;
  bytes: number;
  color: string;
  protected: boolean;
}
export interface Explorer {
  zoomNodeId: number;
  breadcrumbs: { nodeId: number; name: string }[];
  totalBytes: number;
  children: DirectoryChild[];
  sunburst: Slice[];
  treemap: Tile[];
  offset: number;
  hasMore: boolean;
}
export interface Panorama {
  normalBytes: number;
  safeCleanBytes: number;
  reviewCleanBytes: number;
  systemReservedBytes: number;
  freeBytes: number;
}
export interface PageState {
  locale: string;
  phase: string;
  drives: Drive[];
  scan: {
    targetPath: string;
    isVolumeRoot: boolean;
    scannedFiles: number;
    scannedDirs: number;
    scannedAlloc: number;
    unknownBytes: number;
    freeBytes: number;
    elapsedMs: number;
    busyCleaning: boolean;
    cleanupProgress?: {
      phase: 'checking' | 'deleting' | 'updating';
      processed: number;
      total?: number | null;
    } | null;
    generation: number;
  };
  panorama: Panorama;
  smartClean: {
    safeGroups: Group[];
    reviewGroups: Group[];
    systemReserved: { name: string; desc: string; bytes: number }[];
  };
  largeFiles: LargeFile[];
  devCaches: DevItem[];
  explorer: Explorer;
  lastNotice: {
    freedBytes: number;
    deletedCount: number;
    skippedCount: number;
    failedCount?: number;
    notAttemptedCount?: number;
    cancelled?: boolean;
    firstIssue?: { path?: string | null; reason: string; hresult?: number | null } | null;
    remainingTargets?: { nodeId: number; bytes: number }[];
    permanent?: boolean;
    id?: number;
  } | null;
  error?: string | null;
  busy?: boolean;
}
export interface HostTheme {
  background: string;
  surface: string;
  sidebar: string;
  border: string;
  text: string;
  secondary: string;
  accent: string;
  onAccent: string;
  warning: string;
  warningBg: string;
  selected: string;
  hover: string;
  isDark: boolean;
}
export interface Actions {
  'drive.refresh': Record<string, never>;
  'scan.start': { path: string };
  'scan.pickFolder': Record<string, never>;
  'scan.cancel': Record<string, never>;
  'explore.navigate': { nodeId: number };
  'explore.loadMore': { nodeId: number; limit: number; offset?: number };
  'item.reveal': { nodeId: number; path: string };
  'items.trashBatch': {
    permanent: boolean;
    items: { nodeId: number; path: string; expectBytes: number; mode: Mode }[];
  };
}
export type Send = <K extends keyof Actions>(operation: K, args: Actions[K]) => Promise<boolean>;
declare global {
  interface Window {
    quailcrate?: {
      getRevision(): number;
      getState(): Partial<PageState> | null;
      getTheme(): Partial<HostTheme> | null;
      onState(cb: (event: { state: Partial<PageState>; revision: number }) => void): () => void;
      onTheme(cb: (theme: Partial<HostTheme>) => void): () => void;
      send<K extends keyof Actions>(
        op: K,
        args: Actions[K],
      ): Promise<{ value?: { accepted?: boolean }; revision: number }>;
    };
  }
}
