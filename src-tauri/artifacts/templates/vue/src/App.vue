<script setup lang="ts">
import { defineAsyncComponent, h, onErrorCaptured, ref } from 'vue'

const error = ref('')
const UserComponent = defineAsyncComponent({
  loader: () => import('./UserComponent.vue'),
  loadingComponent: () => h('p', { role: 'status' }, '加载组件中…'),
  delay: 200,
  timeout: 10000,
})

onErrorCaptured((cause) => {
  error.value = cause instanceof Error ? cause.message || cause.name : String(cause) || '未知错误'
  console.error('组件预览失败', cause)
  return false
})
</script>

<template>
  <div class="component-preview">
    <p v-if="error" role="alert" class="text-red-600 text-center wrap-anywhere">
      组件预览失败，{{ error }}
    </p>
    <UserComponent v-else />
  </div>
</template>
