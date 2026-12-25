<script setup lang="ts">
import { computed } from "vue";
import { useData } from "vitepress";
import inventory from "../../../../docs/inventory.json";
import ownership from "../../../../docs/owners.json";
// The words are shared with the Zensical build (apps/docs-zensical/scripts/stage.py).
import words from "./document-status.json";

defineProps<{ place: "top" | "foot" }>();

type InventoryEntry = (typeof inventory.entries)[number];

const { page } = useData();
const byPath = new Map(inventory.entries.map((entry) => [entry.path, entry]));
const entry = computed<InventoryEntry | undefined>(() => byPath.get(page.value.relativePath.replaceAll("\\", "/")));
const owner = computed(() => entry.value ? ownership.owners[entry.value.owner as keyof typeof ownership.owners] : undefined);

// Shipped and mixed pages have no notice: their text says what is not there yet.
const notice = computed(() => (words.notices as Record<string, string>)[entry.value?.productStatus ?? ""]);

const audienceText = computed(() => {
  const names = entry.value?.audiences.map((value) => (words.audiences as Record<string, string>)[value] ?? value) ?? [];
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names.join("");
});
</script>

<template>
  <aside v-if="place === 'top' && notice" class="doc-status" aria-label="Document status">{{ notice }}</aside>
  <aside v-else-if="place === 'foot' && entry" class="doc-care" aria-label="About this page">
    Looked after by {{ owner?.name }}, for {{ audienceText }}.
    <a href="/contributing/documentation#choose-the-audience-and-status-first">How status and ownership work</a>
  </aside>
</template>
