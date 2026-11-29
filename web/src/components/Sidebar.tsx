import { Code2, FileBox, Folder, FolderPlus, HardDrive, RefreshCw, Sparkles } from 'lucide-react';
import type { Drive, PageState, View } from '../types';
import { keyPath, MIN_LARGE_FILE_MB, size, total, useText } from '../utils/format';
export default function Sidebar({
  state,
  view,
  path,
  ready,
  busy,
  selectDrive,
  changeView,
  pick,
  refresh,
}: {
  state: PageState;
  view: View;
  path: string;
  ready: boolean;
  busy: boolean;
  selectDrive: (d: Drive) => void;
  changeView: (v: View) => void;
  pick: () => void;
  refresh: () => void;
}) {
  const t = useText();
  const views = [
    {
      key: 'smart' as const,
      icon: Sparkles,
      text: t('智能清理', 'Smart cleanup'),
      count: size(state.panorama.safeCleanBytes + state.panorama.reviewCleanBytes),
    },
    {
      key: 'large' as const,
      icon: FileBox,
      text: t('大文件', 'Large files'),
      count: state.largeFiles.filter((f) => f.bytes >= MIN_LARGE_FILE_MB * 1024 ** 2).length,
    },
    {
      key: 'dev' as const,
      icon: Code2,
      text: t('开发缓存', 'Developer caches'),
      count: size(total(state.devCaches)),
    },
    { key: 'explore' as const, icon: Folder, text: t('目录占用', 'Directory usage'), count: null },
  ];
  return (
    <aside className="sidebar">
      <div className="sidebar-brand">
        <span className="brand-badge">
          <HardDrive size={17} />
        </span>
        <span className="brand-title">{t('空间清理', 'Storage Cleaner')}</span>
      </div>
      <div className="sidebar-content scroll-y">
        <section>
          <div className="nav-group-label with-action">
            {t('磁盘', 'Disks')}
            <button
              className="btn-icon"
              onClick={refresh}
              disabled={busy}
              aria-label={t('刷新磁盘', 'Refresh disks')}
              title={t('刷新磁盘', 'Refresh disks')}
            >
              <RefreshCw size={12} />
            </button>
          </div>
          <div className="drive-list">
            {state.drives.map((d) => {
              const pct = d.total ? (d.used * 100) / d.total : 0,
                active = keyPath(d.root) === keyPath(path);
              return (
                <button
                  key={d.root}
                  className={'drive-card ' + (active ? 'active ' : '') + (pct >= 85 ? 'warn' : '')}
                  aria-pressed={active}
                  onClick={() => selectDrive(d)}
                  disabled={busy}
                >
                  <span className="drive-card-top">
                    <span className="drive-name">
                      {d.label || t('本地磁盘', 'Local disk')} ({d.root.slice(0, 2)})
                    </span>
                    <span className="drive-free mono">
                      {t('剩 ' + size(d.free), size(d.free) + ' free')}
                    </span>
                  </span>
                  <span className="mini-bar">
                    <span
                      className="mini-bar-fill"
                      style={{
                        width: Math.min(100, pct) + '%',
                        background:
                          pct >= 85 ? 'var(--danger)' : pct >= 70 ? 'var(--review)' : 'var(--accent)',
                      }}
                    />
                  </span>
                </button>
              );
            })}
            <button className="btn-pick-folder" onClick={pick} disabled={busy}>
              <FolderPlus size={15} />
              {t('选择文件夹…', 'Choose folder…')}
            </button>
          </div>
        </section>
        <nav>
          <div className="nav-group-label">{t('分类', 'Categories')}</div>
          <div className="nav-list">
            {views.map(({ key, icon: Icon, text, count }) => (
              <button
                key={key}
                className={'nav-item ' + (view === key ? 'active' : '')}
                aria-current={view === key ? 'page' : undefined}
                onClick={() => changeView(key)}
              >
                <span className="nav-icon">
                  <Icon size={16} />
                </span>
                <span className="nav-label">{text}</span>
                {ready && count !== null && (
                  <span className={'nav-pill mono ' + (key === 'smart' ? 'safe' : '')}>{count}</span>
                )}
              </button>
            ))}
          </div>
        </nav>
      </div>
    </aside>
  );
}
