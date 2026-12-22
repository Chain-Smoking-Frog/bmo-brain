<template>
  <!-- The nodes memories are tied to (docs/design.md, 「The screen」): the list of them, or the one open with the
       ways it is said and the memories tied to it. A node is edited and merged here; an org brain's and the one of
       every turn are read alone. -->
  <div class="flex min-h-0 flex-1 flex-col">
    <BrainHeading v-bind="heading" :count="all === null || open !== null ? null : shown.length" />
    <ContentSkeleton v-if="all === null" class="p-3" :rows="8" list-class="flex flex-col gap-2" :label="t('brain.status.loading')">
      <SkeletonBar class="h-8 w-full" />
    </ContentSkeleton>
    <p v-else-if="failure" class="p-4 text-sm text-error">{{ failure }}</p>

    <div v-else-if="nodeId === null" class="min-h-0 flex-1 overflow-y-auto pb-(--bmo-create-room)">
      <p v-if="shown.length === 0" class="p-6 text-center text-sm text-muted">{{ t("brain.node.none") }}</p>
      <MovingList v-else tag="ul" class="flex flex-col" data-nodes>
        <li v-for="node in shown" :key="node.id">
          <button type="button" class="flex w-full items-center gap-2 border-b border-default px-3 py-2 text-start hover:bg-elevated active:bg-accented" @click="emit('node', node.id)">
            <span class="min-w-0 flex-1 truncate text-sm" :title="reader.shown(node.text)">{{ reader.shown(node.text) }}</span>
            <span class="shrink-0 text-sm text-muted">{{ t(`brain.node.type.${node.type}`) }}</span>
          </button>
        </li>
      </MovingList>
    </div>

    <div v-else class="min-h-0 flex-1 overflow-y-auto pb-(--bmo-create-room)">
      <div class="flex flex-col gap-4 p-3">
        <div>
          <UButton size="sm" color="neutral" variant="ghost" icon="i-material-symbols-arrow-back" :label="t('brain.node.all')" @click="emit('node', null)" />
        </div>
        <p v-if="open === null" class="text-sm text-muted">{{ t("brain.node.gone") }}</p>
        <template v-else>
          <div class="flex flex-col gap-2">
            <p class="text-base select-text">{{ reader.shown(open.text) }}</p>
            <p class="text-sm text-muted">{{ t(`brain.node.type.${open.type}`) }}</p>
            <div v-if="editable" class="flex flex-wrap gap-2">
              <UButton size="sm" color="neutral" variant="outline" icon="i-material-symbols-edit-outline" :label="t('brain.action.edit')" @click="askEdit" />
              <UButton v-if="others.length > 0" size="sm" color="neutral" variant="outline" icon="i-material-symbols-merge" :label="t('brain.node.merge')" data-merge-node @click="askMerge" />
            </div>
          </div>

          <section class="flex flex-col gap-2">
            <h3 class="text-sm text-muted">{{ t("brain.node.phrasings") }}</h3>
            <ul class="flex flex-col" data-phrasings>
              <li v-for="phrasing in phrasings" :key="phrasing" class="flex items-center gap-2">
                <span class="min-w-0 flex-1 text-sm break-words select-text">{{ phrasing }}</span>
                <UButton v-if="editable && phrasing !== open.text" size="xs" square color="neutral" variant="ghost" icon="i-material-symbols-close" :aria-label="t('brain.node.remove_phrasing')" :disabled="busy" @click="removePhrasing(phrasing)" />
              </li>
            </ul>
            <form v-if="editable" class="flex gap-2" @submit.prevent="addPhrasing">
              <UInput v-model="added" class="min-w-0 flex-1" :aria-label="t('brain.node.add_phrasing')" :placeholder="t('brain.node.add_phrasing')" />
              <UButton type="submit" color="neutral" variant="outline" :label="t('brain.node.add')" :loading="busy" :disabled="added.trim() === ''" />
            </form>
          </section>

          <section class="flex flex-col gap-2">
            <h3 class="text-sm text-muted">{{ t("brain.node.memories") }}</h3>
            <p v-if="memories.length === 0" class="text-sm text-muted">{{ t("brain.node.untied") }}</p>
            <ul v-else class="flex flex-col divide-y divide-default" data-node-memories>
              <li v-for="memory in memories" :key="memory.id">
                <button type="button" class="flex w-full items-start gap-2 py-2 text-start hover:bg-elevated active:bg-accented" @click="emit('open', memory.id)">
                  <span class="line-clamp-3 min-w-0 flex-1 text-sm">{{ reader.shown(memory.text) }}</span>
                  <span v-if="ends(memory)" class="shrink-0 text-sm text-muted">{{ t("brain.node.tie.ends") }}</span>
                </button>
              </li>
            </ul>
            <div v-if="more">
              <UButton size="sm" color="neutral" variant="ghost" :label="t('brain.node.more')" :loading="reading" @click="readMemories(false)" />
            </div>
          </section>
        </template>
      </div>
    </div>

    <UModal :open="editing" :title="t('brain.action.edit')" @update:open="(value: boolean) => (value ? (editing = true) : editGuard.leave())">
      <template #body>
        <div class="flex flex-col gap-3">
          <UFormField :label="t('brain.field.text')" :help="t('brain.hint.english')">
            <UTextarea v-model="draft" :rows="2" autoresize class="w-full" />
          </UFormField>
          <UFormField v-if="words.english.value !== null" :label="t('brain.label.translated_english')" :help="t('brain.hint.translated_english')">
            <UTextarea v-model="words.english.value" :rows="2" autoresize class="w-full" />
          </UFormField>
          <p v-if="words.fault.value !== null" class="text-sm text-warning">{{ t(faultKey(words.fault.value)) }}</p>
        </div>
      </template>
      <template #footer>
        <div class="flex w-full justify-end gap-2">
          <UButton color="neutral" variant="ghost" :label="t('common.action.cancel')" @click="editGuard.leave()" />
          <UButton :label="t('common.action.save')" :loading="busy || words.busy.value" :disabled="draft.trim() === ''" @click="saveEdit" />
        </div>
      </template>
    </UModal>

    <UModal :open="merging" :title="t('brain.node.merge')" @update:open="(value: boolean) => (value ? (merging = true) : mergeGuard.leave())">
      <template #body>
        <UFormField :label="t('brain.node.merge_into')" :help="t('brain.node.merge_effect')">
          <ChoiceSelect v-model="target" :items="others" value-key="value" class="w-full" />
        </UFormField>
      </template>
      <template #footer>
        <div class="flex w-full justify-end gap-2">
          <UButton color="neutral" variant="ghost" :label="t('common.action.cancel')" @click="mergeGuard.leave()" />
          <UButton :label="t('brain.node.merge')" :loading="busy" :disabled="target === ''" @click="merge" />
        </div>
      </template>
    </UModal>
  </div>
</template>

<script setup lang="ts">
import { useCloseGuard } from "bmo-ui/app/domain/form-save";
import { useIsland } from "bmo-ui/app/domain/island";
import { askQuestion } from "bmo-ui/app/domain/question";
import BrainHeading from "./BrainHeading.vue";
import * as api from "../domain/brain-api";
import { faultKey, useEnglishWords, useReading } from "../domain/brain-reading";

import type { Memory } from "../domain/brain-api";
import type { Heading } from "../domain/brain-heading";

const props = defineProps<{
  heading: Heading;
  brainId: number;
  nodeId: number | null;
  q: string;
  changes: number;
  readOnly: boolean;
}>();

const emit = defineEmits<{ node: [id: number | null]; open: [id: number]; changed: [] }>();

const { t } = useI18n();
const island = useIsland(t);
const reader = useReading();

const all = ref<Memory[] | null>(null);
const failure = ref("");
const phrasings = ref<string[]>([]);
const memories = ref<Memory[]>([]);
const more = ref(false);
const reading = ref(false);
const busy = ref(false);
const added = ref("");
const editing = ref(false);
const draft = ref("");
const merging = ref(false);
const target = ref("");
const words = useEnglishWords(() => draft.value);

const shown = computed(() => {
  const sought = props.q.trim().toLocaleLowerCase();

  return (all.value ?? [])
    .filter((node) => sought === "" || node.text.toLocaleLowerCase().includes(sought) || reader.shown(node.text).toLocaleLowerCase().includes(sought))
    .sort((a, b) => a.type.localeCompare(b.type) || a.text.localeCompare(b.text));
});
const open = computed(() => all.value?.find((node) => node.id === props.nodeId) ?? null);
const editGuard = useCloseGuard(editing, () => draft.value !== open.value?.text, t);
const mergeGuard = useCloseGuard(merging, () => target.value !== "", t);
// The node of every turn stays as it is, as an org brain's and a fixed or held one do.
const editable = computed(() => open.value !== null && !props.readOnly && open.value.key !== "node:always" && !open.value.fixed && !open.value.heldBy);
const others = computed(() =>
  (all.value ?? [])
    .filter((node) => node.id !== props.nodeId && node.type === open.value?.type && node.key !== "node:always" && !node.fixed && !node.heldBy)
    .map((node) => ({ value: String(node.id), label: reader.shown(node.text) }))
);

watch(all, (found) => reader.want((found ?? []).map((node) => node.text)));
watch(memories, (found) => reader.want(found.map((memory) => memory.text)));

async function readNodes(): Promise<void> {
  try {
    all.value = await api.nodes(props.brainId);
    failure.value = "";
  } catch (error) {
    all.value = [];
    failure.value = t("brain.error.read");
    island.fail(error, t("brain.error.read"));
  }
}

// The tied memories read from their start, or one page further.
async function readMemories(afresh: boolean): Promise<void> {
  const nodeId = props.nodeId;

  if (nodeId === null) return;

  reading.value = true;

  try {
    const after = afresh ? null : (memories.value[memories.value.length - 1]?.id ?? null);
    const page = await api.memoryPage(props.brainId, { nodeId, status: "active,pending" }, "id", after);

    if (props.nodeId !== nodeId) return;

    memories.value = afresh ? page.items : [...memories.value, ...page.items];
    more.value = page.more;
  } catch (error) {
    island.fail(error, t("brain.error.read"));
  } finally {
    reading.value = false;
  }
}

async function readOpen(): Promise<void> {
  const nodeId = props.nodeId;

  if (nodeId === null) return;

  void readMemories(true);

  try {
    const found = await api.phrasings(props.brainId, nodeId);

    if (props.nodeId === nodeId) phrasings.value = found;
  } catch (error) {
    island.fail(error, t("brain.error.read"));
  }
}

watch(
  () => props.brainId,
  () => {
    all.value = null;
  }
);
watch(() => [props.brainId, props.changes], () => void readNodes(), { immediate: true });
watch(
  () => [props.brainId, props.nodeId],
  () => {
    phrasings.value = [];
    memories.value = [];
    more.value = false;
    added.value = "";
    void readOpen();
  },
  { immediate: true }
);
watch(
  () => props.changes,
  () => void readOpen()
);

function ends(memory: Memory): boolean {
  return (memory.nodes ?? []).some((link) => link.id === props.nodeId && link.relation === "ends");
}

async function write(change: () => Promise<void>): Promise<void> {
  busy.value = true;

  try {
    await change();
  } catch (error) {
    island.fail(error, t("brain.error.save"));
  } finally {
    busy.value = false;
  }
}

function addPhrasing(): void {
  const node = props.nodeId;
  const text = added.value.trim();

  if (node === null || text === "") return;

  void write(async () => {
    phrasings.value = await api.addPhrasing(props.brainId, node, text);
    added.value = "";
  });
}

async function removePhrasing(text: string): Promise<void> {
  const node = props.nodeId;

  if (node === null || !(await askQuestion({ title: t("brain.node.remove_phrasing"), effect: text, confirm: t("brain.node.remove") }))) return;

  void write(async () => {
    phrasings.value = await api.removePhrasing(props.brainId, node, text);
  });
}

function askEdit(): void {
  draft.value = open.value?.text ?? "";
  editing.value = true;
}

async function saveEdit(): Promise<void> {
  const found = open.value;
  const text = await words.ready();

  if (found === null || text === null) return;

  await write(async () => {
    // A node's new words are a new version of it, which is the one open from here.
    const written = await api.writeVersion(props.brainId, found.id, { text });

    editing.value = false;
    emit("changed");
    emit("node", written.id);
  });
}

function askMerge(): void {
  target.value = "";
  merging.value = true;
}

function merge(): void {
  const found = open.value;
  const into = all.value?.find((node) => node.id === Number(target.value));

  if (found === null || into === undefined) return;

  void write(async () => {
    const written = await api.mergeMemories(props.brainId, [into.id, found.id], into.type, into.text);

    merging.value = false;
    emit("changed");
    emit("node", written.id);
  });
}
</script>
