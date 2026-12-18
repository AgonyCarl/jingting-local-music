/**
 * 应用引导。
 *
 * T01 阶段只负责：创建 app、挂载根组件、引入样式。
 * 路由（router）、状态（pinia）、全局快捷键、事件监听由 T04 / T05 追加。
 */
import { createApp } from 'vue';

import App from '@/App.vue';
import '@/styles/tokens.css';
import '@/styles/base.css';
import '@/styles/themes.css';

const app = createApp(App);
app.mount('#app');
