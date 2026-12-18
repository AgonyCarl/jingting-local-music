/**
 * 应用引导。
 *
 * - 挂 Pinia（状态）与 vue-router（懒加载路由）；
 * - 引入设计 token / 基础样式 / 主题 / 通用控件样式；
 * - 主题、快捷键、事件订阅由 `App.vue` 在挂载时统一注册。
 */
import { createApp } from 'vue';
import { createPinia } from 'pinia';

import App from '@/App.vue';
import router from '@/router';
import '@/styles/tokens.css';
import '@/styles/base.css';
import '@/styles/themes.css';
import '@/styles/widgets.css';

const app = createApp(App);
app.use(createPinia());
app.use(router);
app.mount('#app');
