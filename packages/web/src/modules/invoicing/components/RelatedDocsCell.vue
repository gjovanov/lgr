<template>
  <!-- The sales list's „Свързани документи" cell: the documents this one goes with, one under the other.
         - The invoice a credit or debit note corrects (a till storno's original sale too), or the proforma or the offer
           an invoice was made from: a link to that document's form.
         - The declaration of conformity and the handover protocol printed for it, each under the number its first
           print gave it: a click downloads that same document as a PDF (`useRowPrint#printCompanion`), so nothing is
           numbered from the list.
       More than one stand in small type, a line each: three fit the 36 px row, so the row stays one line tall, and the
       column is no wider than a number. FR-22.23: a column of their own did not fit; its header alone took 127 px,
       and a page holding an invoice for a cash sale ran 70 px past 1366. -->
  <div v-if="count" class="related-docs" :class="{ 'related-docs--stacked': count > 1 }">
    <EntityLink
      v-if="item.relatedInvoiceId"
      :label="item.relatedInvoiceNumber || ''"
      :to="{ name: 'invoicing.sales.edit', params: { id: item.relatedInvoiceId } }"
    />
    <EntityLink v-if="item.proformaId" :label="item.proformaNumber || ''" :to="{ name: 'invoicing.proforma.edit', params: { id: item.proformaId } }" />
    <span v-else-if="item.proformaNumber">{{ item.proformaNumber }}</span>
    <EntityLink v-else-if="item.offerId" :label="item.offerNumber || ''" :to="{ name: 'invoicing.offer.edit', params: { id: item.offerId } }" />
    <button
      v-for="c in companions"
      :key="c.kind"
      type="button"
      class="companion-link text-primary"
      :title="`${$t(c.i18n)} · PDF`"
      :data-testid="`companion-${c.kind}`"
      @click.stop="emit('print', c)"
    >
      <v-icon size="12" class="companion-link__icon">mdi-file-pdf-box</v-icon>{{ c.number }}
    </button>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import EntityLink from 'ui-shared/components/EntityLink'
import { rowCompanions, type RowCompanion } from '../composables/useRowPrint'

/** What the list's rows carry of the documents they go with (`document-list.ts` resolves the numbers). */
export interface RelatedDocsRow {
  relatedInvoiceId?: string | null
  relatedInvoiceNumber?: string | null
  proformaId?: string | null
  proformaNumber?: string | null
  offerId?: string | null
  offerNumber?: string | null
  certificateNumber?: string | null
  ppProtocolNumber?: string | null
}

const props = defineProps<{ item: RelatedDocsRow }>()
const emit = defineEmits<{ print: [companion: RowCompanion] }>()

const companions = computed(() => rowCompanions(props.item))
/** How many lines the cell holds: the corrected invoice, the quote, and each companion with a number. */
const count = computed(() =>
  (props.item.relatedInvoiceId ? 1 : 0)
  + (props.item.proformaId || props.item.proformaNumber || props.item.offerId ? 1 : 0)
  + companions.value.length,
)
</script>

<style scoped>
.related-docs {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
}
/* More than one: small type, an 11 px line each, so three take 33 px of the 36 px row (at 12 px they filled it, and
   its border made it 37). The numbers are capitals and digits: nothing hangs below the line, so nothing is cut. */
.related-docs--stacked {
  font-size: 0.75rem;
  line-height: 11px;
}
.related-docs--stacked > * {
  height: 11px;
}
.related-docs--stacked :deep(.entity-link),
.related-docs--stacked > span {
  font-size: inherit;
  line-height: inherit;
}
.companion-link {
  display: inline-flex;
  align-items: center;
  font: inherit;
  font-size: 0.75rem;
  line-height: inherit;
  white-space: nowrap;
  background: none;
  border: 0;
  padding: 0;
  cursor: pointer;
}
.companion-link:hover,
.companion-link:focus-visible {
  text-decoration: underline;
}
.companion-link:focus-visible {
  outline: 2px solid rgb(var(--v-theme-primary));
  outline-offset: 1px;
}
.companion-link__icon {
  margin-right: 2px;
}
</style>
