/**
 * 路由表（架构 §3.2）。
 *
 * - 10 个视图全部**懒加载**（`() => import(...)`），冷启动只下载首屏 chunk；
 * - 使用 hash 历史：Tauri 内嵌资源下不依赖服务端 fallback，刷新不会 404；
 * - 路由名与 `SideNav` / `TopBar` / `PlayerBar` 中 `router.push({ name })` 保持一致：
 *   `songs` / `albums` / `album` / `artists` / `artist` / `favorites` /
 *   `playlist` / `search` / `nowPlaying` / `settings`。
 */

import { createRouter, createWebHashHistory } from 'vue-router';

const routes = [
  { path: '/', redirect: { name: 'songs' } },
  {
    path: '/songs',
    name: 'songs',
    component: () => import('@/views/SongsView.vue'),
    meta: { title: '歌曲' },
  },
  {
    path: '/albums',
    name: 'albums',
    component: () => import('@/views/AlbumsView.vue'),
    meta: { title: '专辑' },
  },
  {
    path: '/albums/:id',
    name: 'album',
    component: () => import('@/views/AlbumDetailView.vue'),
    props: true,
    meta: { title: '专辑详情' },
  },
  {
    path: '/artists',
    name: 'artists',
    component: () => import('@/views/ArtistsView.vue'),
    meta: { title: '艺术家' },
  },
  {
    path: '/artists/:id',
    name: 'artist',
    component: () => import('@/views/ArtistDetailView.vue'),
    props: true,
    meta: { title: '艺术家详情' },
  },
  {
    path: '/favorites',
    name: 'favorites',
    component: () => import('@/views/FavoritesView.vue'),
    meta: { title: '收藏夹' },
  },
  {
    path: '/playlists/:id',
    name: 'playlist',
    component: () => import('@/views/PlaylistDetailView.vue'),
    props: true,
    meta: { title: '歌单详情' },
  },
  {
    path: '/search',
    name: 'search',
    component: () => import('@/views/SearchView.vue'),
    meta: { title: '搜索' },
  },
  {
    path: '/now-playing',
    name: 'nowPlaying',
    component: () => import('@/views/NowPlayingView.vue'),
    meta: { title: '正在播放' },
  },
  {
    path: '/settings',
    name: 'settings',
    component: () => import('@/views/SettingsView.vue'),
    meta: { title: '设置' },
  },
  { path: '/:pathMatch(.*)*', redirect: { name: 'songs' } },
];

const router = createRouter({
  history: createWebHashHistory(),
  routes,
});

export default router;
