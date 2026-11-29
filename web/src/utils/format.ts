import { createContext, useContext } from 'react';

export const MIN_LARGE_FILE_MB = 100;

export const Locale = createContext('zh-CN');
export function useText() {
  const en = useContext(Locale).toLowerCase().startsWith('en');
  return (zh: string, english: string) => (en ? english : zh);
}

export function size(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  const n = Math.max(0, bytes || 0);
  const i = n < 1 ? 0 : Math.min(units.length - 1, Math.floor(Math.log(n) / Math.log(1024)));
  return (n / 1024 ** i).toFixed(i && n < 100 * 1024 ** i ? 1 : 0) + ' ' + units[i];
}
export function keyPath(path: string) {
  return path
    .replace(/^\\\\\?\\UNC\\/i, '\\\\')
    .replace(/^\\\\\?\\/, '')
    .replace(/\//g, '\\')
    .replace(/\\+$/, '')
    .toLowerCase();
}
export function total(items: { bytes: number }[]) {
  return items.reduce((sum, item) => sum + item.bytes, 0);
}
