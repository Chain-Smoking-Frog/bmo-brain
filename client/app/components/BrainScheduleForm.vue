<template>
  <!-- A schedule written anew: the common shapes by fields, the rest as JSON, and what the brain reads of it shown
       before it is saved. -->
  <UModal :open="open" :title="t('brain.schedule.edit')" @update:open="(value: boolean) => value || guard.leave()">
    <template #body>
      <div class="flex flex-col gap-3">
        <USwitch v-if="fields" :model-value="false" :label="t('brain.schedule.json')" data-schedule-json @update:model-value="writeJson" />

        <UFormField v-if="!fields" :label="t('brain.schedule.json')" :error="fault">
          <UTextarea v-model="json" :rows="10" autoresize class="w-full font-mono text-sm" />
        </UFormField>
        <template v-else>
          <UFormField v-if="fields.kind === 'at'" :label="t('brain.schedule.field.at')">
            <UInput v-model="fields.at" type="datetime-local" class="w-full" />
          </UFormField>
          <template v-else>
            <div class="grid grid-cols-2 gap-3">
              <UFormField :label="t('brain.schedule.field.n')">
                <UInput v-model.number="fields.n" type="number" :min="1" class="w-full" />
              </UFormField>
              <UFormField :label="t('brain.schedule.field.unit')">
                <USelect v-model="fields.unit" :items="unitItems" class="w-full" />
              </UFormField>
            </div>
            <UFormField :label="t('brain.schedule.field.from')">
              <USelect v-model="fields.from" :items="fromItems" class="w-full" />
            </UFormField>
            <UFormField v-if="fields.unit === 'week'" :label="t('brain.schedule.field.weekdays')">
              <USelect v-model="fields.weekdays" :items="weekdayItems" multiple class="w-full" />
            </UFormField>
            <UFormField v-if="takesTimes(fields.unit)" :label="t('brain.schedule.field.times')">
              <UInput v-model="fields.times" placeholder="09:00, 18:00" class="w-full" data-times />
            </UFormField>
          </template>
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <UFormField :label="t('brain.schedule.field.until')">
              <UInput v-model="fields.until" type="datetime-local" class="w-full" />
            </UFormField>
            <UFormField :label="t('brain.schedule.field.count')">
              <UInput :model-value="fields.count" type="number" :min="1" class="w-full" @update:model-value="fields.count = String($event ?? '')" />
            </UFormField>
          </div>
          <UFormField :label="t('brain.schedule.field.condition')">
            <UTextarea v-model="fields.condition" :rows="2" autoresize class="w-full" />
          </UFormField>
        </template>

        <!-- A condition typed in another language is saved in the English confirmed here. -->
        <UFormField v-if="conditionWords.english.value !== null" :label="t('brain.label.translated_english')" :help="t('brain.hint.translated_english')">
          <UTextarea v-model="conditionWords.english.value" :rows="2" autoresize class="w-full" />
        </UFormField>
        <p v-if="conditionWords.fault.value !== null" class="text-sm text-warning">{{ t(faultKey(conditionWords.fault.value)) }}</p>

        <p v-if="refused" class="break-words text-sm text-error" data-refused>{{ refused }}</p>
        <BrainReading v-if="preview" :schedule="preview.schedule" :reading="preview.reading" data-preview />
      </div>
    </template>
    <template #footer>
      <div class="flex w-full justify-end gap-2">
        <UButton color="neutral" variant="ghost" :label="t('common.action.cancel')" @click="guard.leave()" />
        <UButton data-schedule-save :label="t('common.action.save')" :loading="saving || conditionWords.busy.value" :disabled="!changed || preview === null" @click="save" />
      </div>
    </template>
  </UModal>
</template>

<script setup lang="ts">
import { useCloseGuard } from "bmo-ui/app/domain/form-save";
import BrainReading from "./BrainReading.vue";
import * as api from "../domain/brain-api";
import { faultKey, useEnglishWords } from "../domain/brain-reading";
import { fieldsOf, takesTimes, UNITS, WEEKDAYS, weekdayName, withFields } from "../domain/brain-schedule";

import type { ScheduleReading } from "../domain/brain-api";
import type { Fields, Schedule } from "../domain/brain-schedule";

// How long the draft rests before it is read, so a word being typed is not asked about letter by letter.
const REST_MS = 400;

const props = defineProps<{ brainId: number; memoryId: number; schedule: Schedule }>();
const emit = defineEmits<{ saved: [memoryId: number] }>();
const open = defineModel<boolean>("open", { required: true });

const { t, locale } = useI18n();

// The schedule as it stood when the form opened: a read that comes while it stands open overwrites nothing.
const opened = shallowRef<Schedule>(props.schedule);
const openedDraft = ref("");
const fields = ref<Fields | null>(null);
const json = ref("");
const saving = ref(false);
const refused = ref("");
const preview = ref<{ schedule: Schedule; reading: ScheduleReading } | null>(null);

const draft = (): string => JSON.stringify(fields.value ?? json.value);
const changed = computed(() => draft() !== openedDraft.value);

const parsed = computed<Schedule | null>(() => {
  if (fields.value !== null) return withFields(opened.value, fields.value);

  try {
    return JSON.parse(json.value) as Schedule;
  } catch {
    return null;
  }
});
const conditionWords = useEnglishWords(() => parsed.value?.condition ?? "");
const fault = computed(() => (fields.value === null && parsed.value === null ? t("brain.schedule.json_fault") : undefined));

watch(open, (value) => {
  if (!value) return;

  opened.value = props.schedule;
  fields.value = fieldsOf(opened.value);
  json.value = fields.value === null ? JSON.stringify(opened.value, null, 2) : "";
  openedDraft.value = draft();
});

function writeJson(): void {
  json.value = JSON.stringify(parsed.value, null, 2);
  fields.value = null;
}

let resting: ReturnType<typeof setTimeout> | undefined;
let asked = 0;

// Saving stands only on a preview of the draft as it is: any change takes the preview away.
watch(
  () => (open.value && parsed.value !== null ? JSON.stringify(parsed.value) : null),
  (written) => {
    clearTimeout(resting);
    preview.value = null;
    refused.value = "";

    const at = ++asked;

    if (written === null) return;

    resting = setTimeout(async () => {
      const schedule = JSON.parse(written) as Schedule;

      try {
        const reading = await api.previewSchedule(props.brainId, schedule);

        if (at === asked) preview.value = { schedule, reading };
      } catch (error) {
        if (at === asked) refused.value = api.refusalWords(error) ?? t("brain.error.read");
      }
    }, REST_MS);
  }
);

onBeforeUnmount(() => clearTimeout(resting));

const guard = useCloseGuard(open, () => changed.value, t);

async function save(): Promise<void> {
  const schedule = preview.value!.schedule;
  const condition = schedule.condition ? await conditionWords.ready() : null;

  if (schedule.condition && condition === null) return;

  saving.value = true;

  try {
    const written = await api.writeVersion(props.brainId, props.memoryId, { schedule: condition === null ? schedule : { ...schedule, condition } });

    open.value = false;
    emit("saved", written.id);
  } catch (error) {
    refused.value = api.refusalWords(error) ?? t("brain.error.save");
  } finally {
    saving.value = false;
  }
}

const unitItems = computed(() => UNITS.map((value) => ({ value, label: t(`brain.schedule.unit.${value}`) })));
const fromItems = computed(() => (["calendar", "done"] as const).map((value) => ({ value, label: t(`brain.schedule.from.${value}`) })));
const weekdayItems = computed(() => WEEKDAYS.map((value) => ({ value, label: weekdayName(value, String(locale.value)) })));
</script>
