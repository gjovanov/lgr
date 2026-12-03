<template>
  <div class="d-flex align-center ga-1">
    <!-- „Цена на изписване": what the goods of a dispatch or a transfer are written out at, picked from the article's
         prices with the tag icon, as an invoice line's „Избор на цена". -->
    <PriceSelectButton
      v-if="discharge && !disabled"
      :product-id="productId || undefined"
      :org-url="orgUrl"
      :currency="currency"
      :quantity="Number(quantity) || 1"
      :label="$t('warehouse.dischargePrice')"
      :extra-options="costOptions"
      :active-price="Number(modelValue) || 0"
      @select="emit('update:modelValue', $event.price)"
    />
    <DecimalField
      :model-value="modelValue"
      :decimals="PRICE_DECIMALS"
      :min-decimals="2"
      density="compact"
      hide-details
      variant="underlined"
      class="flex-grow-1"
      :disabled="disabled"
      @update:model-value="emit('update:modelValue', $event)"
    />
  </div>
</template>

<script setup lang="ts">
/**
 * A stock movement line's unit cost: the figure, and on a dispatch or a transfer (`discharge`) the picker of the
 * price the goods are written out at — the average cost where they are, the article's purchase price, its selling
 * price and every named price („Цена на едро", „Цена 1…N"), as `/pricing/options?all=true` lists them for an invoice
 * line.
 *
 * ⚠ What it picks is the LINE's price, the one the movement shows and the warehouse-operations report prints. It is
 * not what the goods are valued at: a dispatch consumes the source's own cost and a transfer between two of our own
 * warehouses arrives at it (`warehouse.service#bookMovement`, #778). Only goods arriving from an external warehouse,
 * or leaving one where they have no level, take the line's figure — as they do when it is typed.
 */
import { useI18n } from 'vue-i18n'
import PriceSelectButton from 'ui-shared/components/PriceSelectButton.vue'
import DecimalField from 'ui-shared/components/DecimalField.vue'
import { PRICE_DECIMALS } from 'ui-shared/composables/price-precision'
import type { PriceOption } from 'ui-shared/composables/usePriceOptions'
import { listStockLevels } from '../api/stock-levels'
import { getProduct } from '../api/products'

const props = defineProps<{
  modelValue?: number | string | null
  productId?: string | null
  /** The warehouse whose stock the line shows: its average cost is the first price offered. */
  warehouseId?: string | null
  quantity?: number | string | null
  /** Offer the picker: a dispatch or a transfer. */
  discharge?: boolean
  disabled?: boolean
  orgUrl: string
  currency?: string
}>()

const emit = defineEmits<{ 'update:modelValue': [value: number] }>()

const { t } = useI18n()

/**
 * The cost figures the picker lists before the article's prices, read when it opens: the average cost of the
 * article's level in the line's warehouse, and its purchase price. A figure of zero, or one that cannot be read
 * (no level there, a warehouse that keeps no stock), is left out.
 */
async function costOptions(): Promise<PriceOption[]> {
  const productId = props.productId ? String(props.productId) : ''
  if (!productId) return []
  const [level, product] = await Promise.all([
    props.warehouseId
      ? listStockLevels({ productId, warehouseId: props.warehouseId, size: 1 })
        .then(r => r.stockLevels?.[0])
        .catch(() => /* no level to read: the average is left out, as the doc comment says */ undefined)
      : Promise.resolve(undefined),
    getProduct(productId)
      .then(r => r.product)
      .catch(() => /* the article cannot be read: its purchase price is left out, the menu still lists its prices */ undefined),
  ])
  const out: PriceOption[] = []
  const avg = Number(level?.avgCost)
  if (avg > 0) out.push({ key: 'cost-average', name: t('warehouse.avgCost'), price: avg, type: 'cost' })
  const purchase = Number(product?.purchasePrice)
  if (purchase > 0) out.push({ key: 'cost-purchase', name: t('warehouse.purchasePrice'), price: purchase, type: 'cost' })
  return out
}
</script>
