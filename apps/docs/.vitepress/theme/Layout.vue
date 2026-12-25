<script setup lang="ts">
import DefaultTheme from "vitepress/theme";
import DocumentGovernance from "./DocumentGovernance.vue";
</script>

<template>
  <DefaultTheme.Layout>
    <template #doc-before>
      <DocumentGovernance place="top" />
    </template>
    <template #doc-after>
      <DocumentGovernance place="foot" />
    </template>
  </DefaultTheme.Layout>
</template>
