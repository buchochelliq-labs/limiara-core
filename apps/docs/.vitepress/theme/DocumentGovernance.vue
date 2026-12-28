<script setup lang="ts">
import { computed } from "vue";
import { useData } from "vitepress";
// The words are shared with the Zensical build (apps/docs-zensical/scripts/stage.py).
import words from "./document-status.json";

defineProps<{ place: "top" | "foot" }>();

// Set for each page by the site's configuration, so that the site carries no list of every page.
type Governance = { status: string; audiences: string[]; owner: string };

const { page } = useData();
const entry = computed<Governance | undefined>(() => page.value.frontmatter.governance);

// Shipped and mixed pages have no notice: their text says what is not there yet.
const notice = computed(() => (words.notices as Record<string, string>)[entry.value?.status ?? ""]);

const audienceText = computed(() => {
  const names = entry.value?.audiences.map((value) => (words.audiences as Record<string, string>)[value] ?? value) ?? [];
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names.join("");
});
</script>

<template>
  <aside v-if="place === 'top' && notice" class="doc-status" aria-label="Document status">{{ notice }}</aside>
  <aside v-else-if="place === 'foot' && entry" class="doc-care" aria-label="About this page">
    Looked after by {{ entry.owner }}, for {{ audienceText }}.
    <a href="/contributing/documentation#choose-the-audience-and-status-first">How status and ownership work</a>
  </aside>
</template>
