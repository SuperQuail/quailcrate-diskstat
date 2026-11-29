import { EMPTY_STATE } from './empty';
import type {
  CleanItem,
  DevItem,
  DirectoryChild,
  Explorer,
  Group,
  LargeFile,
  PageState,
  SelectedTarget,
} from './types';
import { keyPath, total } from './utils/format';

const gb = (n: number) => Math.round(n * 1024 ** 3);
const colors = ['#cba6f7', '#89b4fa', '#a6e3a1', '#f5c2e7', '#fab387', '#94e2d5'];
export function sample(root = 'C:\\', generation = 1): PageState {
  const join = (tail: string) => root.replace(/\\$/, '') + '\\' + tail;
  const item = (
    nodeId: number,
    name: string,
    path: string,
    n: number,
    ageDays: number,
    mode: CleanItem['mode'] = 'emptyChildren',
  ): CleanItem => ({
    id: String(nodeId),
    nodeId,
    name,
    path: join(path),
    bytes: gb(n),
    ageDays,
    appRunning: false,
    mode,
  });
  const group = (
    id: string,
    tier: Group['tier'],
    title: string,
    desc: string,
    items: CleanItem[],
  ): Group => ({ id, tier, title, desc, items, totalBytes: total(items) });
  const pkg = item(25, 'Cargo 下载缓存', 'Users\\admin\\.cargo\\registry\\cache', 2.4, 71);
  const safeGroups = [
    group('win.temp', 'safe', '临时文件', 'AppData\\Local\\Temp、Windows\\Temp', [
      item(20, '用户临时目录', 'Users\\admin\\AppData\\Local\\Temp', 3.62, 0),
      item(21, '系统临时目录', 'Windows\\Temp', 1.2, 3),
    ]),
    group('win.update', 'safe', '系统更新残留', '已安装补丁的下载包', [
      item(22, '更新下载目录', 'Windows\\SoftwareDistribution\\Download', 6.4, 14),
    ]),
    group('browser.chromium', 'safe', '浏览器缓存', 'Chromium 内核缓存', [
      item(
        23,
        'Edge 缓存',
        'Users\\admin\\AppData\\Local\\Microsoft\\Edge\\User Data\\Default\\Cache',
        2.8,
        2,
      ),
    ]),
    group('dev.pkg_caches', 'safe', '包管理器缓存', '下载的软件包', [pkg]),
  ];
  const iso = item(26, 'Win11.iso', 'Users\\admin\\Downloads\\Win11.iso', 6.2, 84, 'removeFile');
  const reviewGroups = [
    group('user.old_installers', 'review', '旧安装包', '下载目录中超过 60 天的安装包', [iso]),
    group('wechat.media', 'review', '聊天媒体与附件', '微信接收的视频和文件', [
      item(27, '视频', 'Users\\admin\\Documents\\WeChat Files\\wxid_1\\FileStorage\\Video', 8.5, 9),
    ]),
  ];
  const devCaches: DevItem[] = [
    {
      ...item(28, 'target', 'Dev\\rust-media-engine\\target', 11.4, 89, 'removeDir'),
      project: 'rust-media-engine',
      tag: 'Rust',
      kind: 'target',
      tier: 'review',
    },
    {
      ...item(29, 'node_modules', 'Dev\\web-studio\\node_modules', 4.5, 18, 'removeDir'),
      project: 'web-studio',
      tag: 'Node',
      kind: 'node_modules',
      tier: 'review',
    },
    { ...pkg, project: 'Cargo 下载缓存', tag: 'Cargo', kind: 'cache', tier: 'safe' },
  ];
  const largeFiles: LargeFile[] = [
    {
      ...item(30, 'ext4.vhdx', 'Users\\admin\\AppData\\Local\\Docker\\wsl\\disk\\ext4.vhdx', 42.6, 0),
      category: 'image',
      tag: 'Docker',
      protected: true,
    },
    { ...item(31, '拍摄素材.mp4', 'Users\\admin\\Videos\\拍摄素材.mp4', 8.4, 23), category: 'video' },
    { ...iso, category: 'image' },
    { ...item(32, 'backup.zip', 'Users\\admin\\Downloads\\backup.zip', 1.8, 34), category: 'archive' },
  ];
  const safe = safeGroups.reduce((s, g) => s + g.totalBytes, 0);
  const review =
    reviewGroups.reduce((s, g) => s + g.totalBytes, 0) + total(devCaches.filter((d) => d.nodeId !== 25));
  const drives = [
    ['C', '系统盘', 512, 467.8],
    ['D', '数据盘', 1024, 628],
    ['E', '归档盘', 256, 96],
  ].map(([id, label, cap, used]) => ({
    id: String(id),
    root: id + ':\\',
    label: String(label),
    bus: 'NVMe',
    total: gb(+cap),
    used: gb(+used),
    free: gb(+cap - +used),
    scanned: keyPath(root) === String(id).toLowerCase() + ':',
  }));
  const drive = drives.find((d) => root.startsWith(d.root)) || drives[0];
  const state: PageState = {
    ...EMPTY_STATE,
    phase: 'ready',
    drives,
    scan: {
      ...EMPTY_STATE.scan,
      targetPath: root,
      generation,
      isVolumeRoot: keyPath(drive.root) === keyPath(root),
      scannedFiles: 642190,
      scannedDirs: 81402,
      scannedAlloc: drive.used,
      elapsedMs: 1680,
      freeBytes: drive.free,
    },
    smartClean: {
      safeGroups,
      reviewGroups,
      systemReserved: [
        { name: 'pagefile.sys / hiberfil.sys', desc: '虚拟内存与休眠镜像', bytes: gb(28.8) },
      ],
    },
    devCaches,
    largeFiles,
    panorama: {
      safeCleanBytes: safe,
      reviewCleanBytes: review,
      systemReservedBytes: gb(28.8),
      freeBytes: drive.free,
      normalBytes: drive.used - safe - review - gb(28.8),
    },
  };
  state.explorer = sampleExplorer(state, 0);
  return state;
}

// Build a small consistent directory tree from the same sample objects shown in the other views.
export function sampleExplorer(state: PageState, zoom: number): Explorer {
  const root = state.scan.targetPath;
  const nodes = new Map<string, DirectoryChild>();
  let nextId = -1;
  const add = (path: string, bytes: number, isDir: boolean, source?: Partial<SelectedTarget>) => {
    const key = keyPath(path);
    const old = nodes.get(key);
    if (old) {
      old.bytes += bytes;
      old.expectBytes = old.bytes;
      return;
    }
    const name = path.split('\\').filter(Boolean).at(-1) || root;
    nodes.set(key, {
      nodeId: source?.nodeId ?? nextId--,
      name,
      path,
      bytes,
      expectBytes: bytes,
      isDir,
      hasChildren: false,
      protected: source?.protected || /^(users|windows|admin|appdata|local)$/i.test(name),
      pct: 0,
      color: colors[nodes.size % colors.length],
      mode: source?.mode ?? (isDir ? 'removeDir' : 'removeFile'),
    });
  };
  const groups = [...state.smartClean.safeGroups, ...state.smartClean.reviewGroups].flatMap(
    (g) => g.items,
  );
  const sources = new Map<string, SelectedTarget>();
  for (const f of state.largeFiles) sources.set(keyPath(f.path), { ...f, mode: 'removeFile' });
  for (const d of state.devCaches) sources.set(keyPath(d.path), { ...d, name: d.project });
  for (const i of groups) sources.set(keyPath(i.path), i);
  for (const i of sources.values()) {
    add(i.path, i.bytes, i.mode !== 'removeFile', i);
    let p = i.path.slice(0, i.path.lastIndexOf('\\'));
    while (keyPath(p) !== keyPath(root) && p.includes('\\')) {
      add(p, i.bytes, true);
      p = p.slice(0, p.lastIndexOf('\\'));
    }
  }
  const byId = new Map([...nodes.values()].map((n) => [n.nodeId, n]));
  const current = byId.get(zoom);
  const path = current?.path || root;
  const direct = (p: string) =>
    [...nodes.values()]
      .filter((n) => keyPath(n.path.slice(0, n.path.lastIndexOf('\\'))) === keyPath(p))
      .sort((a, b) => b.bytes - a.bytes);
  const children = direct(path);
  const totalBytes = total(children);
  for (const n of children) {
    n.pct = n.bytes / (totalBytes || 1);
    n.hasChildren = direct(n.path).length > 0;
  }
  const breadcrumbs: Explorer['breadcrumbs'] = [{ nodeId: 0, name: root }];
  if (current)
    for (const n of [...nodes.values()].sort((a, b) => a.path.length - b.path.length)) {
      if (keyPath(path) === keyPath(n.path) || keyPath(path).startsWith(keyPath(n.path) + '\\'))
        breadcrumbs.push({ nodeId: n.nodeId, name: n.name });
    }
  let x = 0;
  return {
    zoomNodeId: current?.nodeId ?? 0,
    totalBytes,
    breadcrumbs,
    children,
    offset: 0,
    hasMore: false,
    sunburst: children.flatMap((n) => [
      { ...n, depth: 0, parentId: zoom },
      ...direct(n.path).map((c) => ({ ...c, depth: 1, parentId: n.nodeId })),
    ]),
    treemap: children.map((n) => {
      const w = n.pct * 100;
      const tile = { ...n, x, y: 0, w, h: 100, protected: !!n.protected };
      x += w;
      return tile;
    }),
  };
}
export const DEV_SAMPLE_STATE = sample();

export function sampleClean(state: PageState, selected: SelectedTarget[], permanent: boolean) {
  const matches = (path: string) =>
    selected.some(
      (i) => keyPath(i.path) === keyPath(path) || keyPath(path).startsWith(keyPath(i.path) + '\\'),
    );
  const groups = (items: Group[]) =>
    items
      .map((g) => {
        const remaining = g.items.filter((i) => !matches(i.path));
        return { ...g, items: remaining, totalBytes: total(remaining) };
      })
      .filter((g) => g.items.length);
  const smartClean = {
    ...state.smartClean,
    safeGroups: groups(state.smartClean.safeGroups),
    reviewGroups: groups(state.smartClean.reviewGroups),
  };
  const devCaches = state.devCaches.filter((i) => !matches(i.path));
  const smartIds = new Set(
    [...smartClean.safeGroups, ...smartClean.reviewGroups].flatMap((g) => g.items.map((i) => i.nodeId)),
  );
  const safeCleanBytes = smartClean.safeGroups.reduce((s, g) => s + g.totalBytes, 0);
  const reviewCleanBytes =
    smartClean.reviewGroups.reduce((s, g) => s + g.totalBytes, 0) +
    total(devCaches.filter((i) => !smartIds.has(i.nodeId)));
  const freed = total(selected);
  const next: PageState = {
    ...state,
    drives: state.drives.map((d) =>
      state.scan.targetPath.startsWith(d.root)
        ? { ...d, used: d.used - freed, free: d.free + freed }
        : d,
    ),
    scan: {
      ...state.scan,
      scannedAlloc: state.scan.scannedAlloc - freed,
      freeBytes: state.scan.freeBytes + freed,
      busyCleaning: false,
    },
    smartClean,
    devCaches,
    largeFiles: state.largeFiles.filter((i) => !matches(i.path)),
    panorama: {
      ...state.panorama,
      freeBytes: state.panorama.freeBytes + freed,
      safeCleanBytes,
      reviewCleanBytes,
      normalBytes:
        state.panorama.normalBytes +
        state.panorama.safeCleanBytes +
        state.panorama.reviewCleanBytes -
        safeCleanBytes -
        reviewCleanBytes -
        freed,
    },
    lastNotice: {
      freedBytes: freed,
      deletedCount: selected.length,
      skippedCount: 0,
      permanent,
      id: Date.now(),
    },
  };
  return { ...next, explorer: sampleExplorer(next, 0) };
}
