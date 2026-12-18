<script setup lang="ts">
/**
 * 设置页（PRD §5.2(7)）：7 个分组标签页。
 */
import { ref } from 'vue';

import PageHeader from '@/components/common/PageHeader.vue';
import SettingsTabs from '@/components/settings/SettingsTabs.vue';
import GeneralSettings from '@/components/settings/GeneralSettings.vue';
import LibrarySettings from '@/components/settings/LibrarySettings.vue';
import PlaybackSettings from '@/components/settings/PlaybackSettings.vue';
import EqualizerSettings from '@/components/settings/EqualizerSettings.vue';
import ShortcutSettings from '@/components/settings/ShortcutSettings.vue';
import AppearanceSettings from '@/components/settings/AppearanceSettings.vue';
import AboutSettings from '@/components/settings/AboutSettings.vue';
import type { SettingsTabKey } from '@/components/settings/tabs';

const activeTab = ref<SettingsTabKey>('general');
</script>

<template>
  <section class="view">
    <PageHeader title="设置" subtitle="所有设置立即生效并保存到本地" />

    <div class="settings-view">
      <SettingsTabs v-model="activeTab" />

      <div class="settings-view__panel">
        <GeneralSettings v-if="activeTab === 'general'" />
        <LibrarySettings v-else-if="activeTab === 'library'" />
        <PlaybackSettings v-else-if="activeTab === 'playback'" />
        <EqualizerSettings v-else-if="activeTab === 'equalizer'" />
        <ShortcutSettings v-else-if="activeTab === 'shortcut'" />
        <AppearanceSettings v-else-if="activeTab === 'appearance'" />
        <AboutSettings v-else />
      </div>
    </div>
  </section>
</template>

<style scoped>
.settings-view {
  flex: 1 1 auto;
  display: flex;
  min-height: 0;
  overflow: hidden;
}

.settings-view__panel {
  flex: 1 1 auto;
  min-width: 0;
  overflow-y: auto;
  padding: var(--space-6);
}
</style>
