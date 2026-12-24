<template>
  <!-- A schedule read back and its next turns. -->
  <div class="flex flex-col gap-2 text-sm">
    <div v-if="lines" data-reading>
      <p v-for="(line, place) in lines" :key="place" class="break-words">{{ line }}</p>
    </div>
    <p v-else lang="en" class="break-words" data-reading>{{ reading.words }}</p>

    <ul v-if="reading.turns.length > 0" class="flex flex-col gap-1" data-turns>
      <li v-for="turn in reading.turns" :key="turn.at" class="flex items-center gap-2">
        <div class="min-w-0 flex-1 tabular-nums">
          {{ momentText(turn.at, zone, String(locale)) }}
          <span class="text-muted">{{ remainingText(t, turn.at / 1000, now) }}<template v-if="turn.unconfirmed"> · {{ t("brain.schedule.unconfirmed") }}</template></span>
        </div>
        <slot name="turn" :turn="turn" />
      </li>
    </ul>
    <!-- A pause is already said by the reading above. -->
    <p v-if="reading.then !== 'paused'" class="text-muted">{{ t(`brain.schedule.then.${reading.then}`) }}</p>
  </div>
</template>

<script setup lang="ts">
import { remainingText, useNowSeconds } from "bmo-ui/app/domain/time";
import { momentText, readingLines } from "../domain/brain-schedule";

import type { ScheduleReading } from "../domain/brain-api";
import type { Schedule } from "../domain/brain-schedule";

const props = defineProps<{ schedule: Schedule; reading: ScheduleReading }>();

const { t, locale } = useI18n();
const { now } = useNowSeconds();

const zone = computed(() => props.schedule.zone ?? undefined);
const lines = computed(() => readingLines(props.schedule, t, String(locale.value)));
</script>
