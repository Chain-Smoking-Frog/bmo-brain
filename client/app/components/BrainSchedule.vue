<template>
  <!-- The promise a memory carries (docs/design.md, 「The screen」): read back, its next turns, what was told, and
       the changes a person makes to it. Every change is a new version of the memory. -->
  <section class="flex flex-col gap-3" data-schedule>
    <div class="flex items-center gap-1">
      <h3 class="text-base font-semibold">{{ t("brain.schedule.title") }}</h3>
      <UBadge v-if="status" color="neutral" variant="soft" size="sm" data-standing>{{ t(`brain.schedule.standing.${status.standing}`) }}</UBadge>
      <span class="flex-1" />
      <template v-if="status && editable">
        <UTooltip :text="t('brain.schedule.edit')">
          <UButton size="sm" square color="neutral" variant="ghost" icon="i-material-symbols-edit-calendar-outline" :aria-label="t('brain.schedule.edit')" data-schedule-edit @click="editing = true" />
        </UTooltip>
        <UTooltip v-if="status.standing === 'paused'" :text="t('brain.schedule.resume')">
          <UButton size="sm" square color="neutral" variant="ghost" icon="i-material-symbols-play-arrow-outline" :aria-label="t('brain.schedule.resume')" :loading="busy" @click="change({ action: 'resume' })" />
        </UTooltip>
        <UTooltip v-else-if="status.standing === 'due' || status.standing === 'waiting' || status.standing === 'unfound'" :text="t('brain.schedule.pause')">
          <UButton size="sm" square color="neutral" variant="ghost" icon="i-material-symbols-pause-outline" :aria-label="t('brain.schedule.pause')" :loading="busy" @click="change({ action: 'pause' })" />
        </UTooltip>
        <UTooltip :text="t('brain.schedule.remove')">
          <UButton size="sm" square color="error" variant="ghost" icon="i-material-symbols-delete-outline" :aria-label="t('brain.schedule.remove')" :disabled="busy" data-schedule-remove @click="remove" />
        </UTooltip>
      </template>
    </div>

    <ContentSkeleton v-if="status === null && !failed" :rows="3" list-class="flex flex-col gap-2" :label="t('brain.status.loading')">
      <SkeletonBar class="h-4 w-full" />
    </ContentSkeleton>
    <p v-else-if="status === null" class="text-sm text-error">{{ t("brain.error.read") }}</p>

    <template v-else>
      <BrainReading :schedule="status.schedule" :reading="status.reading">
        <template #turn="{ turn }">
          <template v-if="editable && turn.turn !== null && turn.turn !== undefined">
            <UTooltip :text="t('brain.schedule.skip')">
              <UButton size="xs" square color="neutral" variant="ghost" icon="i-material-symbols-skip-next-outline" :aria-label="t('brain.schedule.skip')" :disabled="busy" data-skip @click="change({ action: 'skip', turn: turn.turn })" />
            </UTooltip>
            <UTooltip :text="t('brain.schedule.move')">
              <UButton size="xs" square color="neutral" variant="ghost" icon="i-material-symbols-more-time" :aria-label="t('brain.schedule.move')" :disabled="busy" data-move @click="askMove(turn.turn, turn.shown)" />
            </UTooltip>
          </template>
        </template>
      </BrainReading>

      <div v-if="status.tellings.length > 0" class="flex flex-col gap-1 text-sm" data-tellings>
        <h4 class="text-muted">{{ t("brain.schedule.tellings") }}</h4>
        <div v-for="telling in status.tellings" :key="`${telling.turn}-${telling.nth}`">
          <span class="tabular-nums">{{ momentText(telling.at, status.schedule.zone ?? undefined, String(locale)) }}</span>
          <span :class="telling.failure && !telling.toldAt ? 'text-error' : 'text-muted'">
            · {{ t(telling.toldAt ? "brain.schedule.told" : "brain.schedule.not_told") }}<template v-if="telling.missed > 0"> · {{ t("brain.schedule.missed", { n: telling.missed }) }}</template>
          </span>
          <p v-if="telling.failure && !telling.toldAt" class="break-words text-error">{{ telling.failure }}</p>
        </div>
      </div>
    </template>

    <BrainScheduleForm v-if="status" v-model:open="editing" :brain-id="brainId" :memory-id="memory.id" :schedule="status.schedule" @saved="written" />

    <UModal :open="moving !== null" :title="t('brain.schedule.move')" @update:open="(value: boolean) => value || moveGuard.leave()">
      <template #body>
        <UFormField :label="t('brain.schedule.move_to')" :error="refused || undefined">
          <UInput v-model="moveTo" type="datetime-local" class="w-full" />
        </UFormField>
      </template>
      <template #footer>
        <div class="flex w-full justify-end gap-2">
          <UButton color="neutral" variant="ghost" :label="t('common.action.cancel')" @click="moveGuard.leave()" />
          <UButton :label="t('common.action.save')" :loading="busy" :disabled="moveTo === '' || moveTo === moveFrom" @click="move" />
        </div>
      </template>
    </UModal>
  </section>
</template>

<script setup lang="ts">
import { useCloseGuard } from "bmo-ui/app/domain/form-save";
import { useIsland } from "bmo-ui/app/domain/island";
import { askQuestion } from "bmo-ui/app/domain/question";
import BrainReading from "./BrainReading.vue";
import BrainScheduleForm from "./BrainScheduleForm.vue";
import * as api from "../domain/brain-api";
import { momentText, wallOfShown } from "../domain/brain-schedule";

import type { Memory, ScheduleChange, ScheduleStatus } from "../domain/brain-api";

const props = defineProps<{ brainId: number; memory: Memory; editable: boolean; changes: number }>();
const emit = defineEmits<{ written: [memoryId: number] }>();

const { t, locale } = useI18n();
const island = useIsland(t);

const status = ref<ScheduleStatus | null>(null);
const failed = ref(false);
const busy = ref(false);
const refused = ref("");
const editing = ref(false);
const moving = ref<number | null>(null);
const moveFrom = ref("");
const moveTo = ref("");

async function read(): Promise<void> {
  const id = props.memory.id;

  try {
    const found = await api.scheduleStatus(props.brainId, id);

    if (id === props.memory.id) status.value = found;
    failed.value = false;
  } catch (error) {
    // A promise just removed or closed answers not-found before its row is read again, which takes this away.
    if (id !== props.memory.id || api.refusalCode(error) === "not-found") return;

    failed.value = true;
    island.fail(error, t("brain.error.read"));
  }
}

watch(
  () => [props.brainId, props.memory.id],
  () => {
    status.value = null;
    failed.value = false;
    editing.value = false;
    moving.value = null;
    void read();
  },
  { immediate: true }
);

watch(
  () => props.changes,
  () => void read()
);

// A change writes a new version, whose row is read in this one's place; a turn marked alone leaves the row.
function written(memoryId: number): void {
  emit("written", memoryId);
  if (memoryId === props.memory.id) void read();
}

async function write(act: () => Promise<number>): Promise<boolean> {
  busy.value = true;
  refused.value = "";

  try {
    written(await act());

    return true;
  } catch (error) {
    refused.value = api.refusalWords(error) ?? "";
    island.fail(error, t("brain.error.save"));
    await read();

    return false;
  } finally {
    busy.value = false;
  }
}

function change(asked: Omit<ScheduleChange, "actorName">): Promise<boolean> {
  return write(async () => (await api.changeSchedule(props.brainId, props.memory.id, asked)).memoryId);
}

async function remove(): Promise<void> {
  if (!(await askQuestion({ title: t("brain.schedule.remove_title"), effect: t("brain.schedule.remove_effect"), confirm: t("brain.schedule.remove") }))) return;

  await write(async () => (await api.writeVersion(props.brainId, props.memory.id, { schedule: null })).id);
}

function askMove(turn: number, shown: string): void {
  moveFrom.value = wallOfShown(shown);
  moveTo.value = moveFrom.value;
  refused.value = "";
  moving.value = turn;
}

const moveOpen = computed({
  get: () => moving.value !== null,
  set: (open: boolean) => {
    if (!open) moving.value = null;
  }
});
const moveGuard = useCloseGuard(moveOpen, () => moveTo.value !== moveFrom.value, t);

async function move(): Promise<void> {
  const turn = moving.value!;

  // A refused move keeps what was typed, its reason under the field.
  if (await change({ action: "move", turn, to: moveTo.value })) moving.value = null;
}
</script>
