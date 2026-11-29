import { useState } from 'react';
import { FileBox, Search } from 'lucide-react';
import type { LargeFile } from '../types';
import { Chips, ItemRow, type Selection } from './Rows';
import { MIN_LARGE_FILE_MB, useText } from '../utils/format';

const colors: Record<string, string> = {
  image: 'var(--danger)',
  video: 'var(--video)',
  archive: 'var(--info)',
  other: 'var(--safe)',
};
export default function LargeFilesView({
  items,
  selection,
}: {
  items: LargeFile[];
  selection: Selection;
}) {
  const t = useText(),
    [cat, setCat] = useState('all'),
    [min, setMin] = useState(MIN_LARGE_FILE_MB),
    [query, setQuery] = useState('');
  const q = query.trim().toLowerCase();
  const rows = items.filter(
    (i) =>
      (cat === 'all' || cat === i.category) &&
      i.bytes >= min * 1024 ** 2 &&
      (!q || (i.name + ' ' + i.path).toLowerCase().includes(q)),
  );
  const max = Math.max(1, ...rows.map((i) => i.bytes));
  return (
    <div className="container">
      <div className="filter-bar">
        <Chips
          value={cat}
          change={setCat}
          options={[
            ['all', t('全部', 'All')],
            ['image', t('镜像', 'Disk images')],
            ['video', t('视频', 'Videos')],
            ['archive', t('安装包 / 压缩包', 'Packages / archives')],
            ['other', t('其他', 'Other')],
          ]}
        />
        <div className="filter-controls">
          <select
            className="select-box"
            aria-label={t('最小体积', 'Minimum size')}
            value={min}
            onChange={(e) => setMin(Number(e.target.value))}
          >
            <option value={MIN_LARGE_FILE_MB}>≥ {MIN_LARGE_FILE_MB} MB</option>
            <option value={1024}>≥ 1 GB</option>
            <option value={5120}>≥ 5 GB</option>
          </select>
          <label className="search-wrap">
            <Search className="search-wrap-icon" size={13} />
            <input
              type="search"
              className="search-box-input"
              aria-label={t('搜索文件名或路径', 'Search name or path')}
              placeholder={t('搜索文件名…', 'Search files…')}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
        </div>
      </div>
      <div className="list-card">
        <div className="list-card-body">
          {rows.map((i) => (
            <ItemRow
              key={i.nodeId}
              item={{ ...i, mode: 'removeFile' }}
              selection={selection}
              age={i.ageDays}
              tag={i.tag}
              color={colors[i.category] ?? colors.other}
              bar={i.bytes / max}
              icon={<FileBox size={17} />}
            />
          ))}
          {!rows.length && <p className="empty-list">{t('无匹配文件', 'No matching files')}</p>}
        </div>
      </div>
    </div>
  );
}
