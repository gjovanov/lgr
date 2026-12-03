<template>
  <v-menu :disabled="!productId" location="bottom start" @update:model-value="onOpen">
    <template #activator="{ props: mp }">
      <v-btn
        v-bind="mp"
        :icon="pinned ? 'mdi-tag-check' : 'mdi-tag-multiple-outline'"
        size="x-small"
        variant="text"
        tabindex="-1"
        :density="density"
        :color="productId ? 'primary' : undefined"
        :title="pinned && pinnedTitle ? pinnedTitle : (label || $t('invoicing.selectPrice'))"
        :aria-label="label || $t('invoicing.selectPrice')"
        :data-pinned="pinned ? 'true' : undefined"
      />
    </template>
    <v-list density="compact" min-width="240" max-height="360">
      <v-list-subheader>{{ label || $t('invoicing.selectPrice') }}</v-list-subheader>
      <v-list-item v-if="loading" disabled>
        <v-list-item-title class="text-medium-emphasis">{{ $t('common.loading') }}</v-list-item-title>
      </v-list-item>
      <template v-else>
        <!-- A chosen price can be given back: the line is priced for the client again. Offered only where the
             screen keeps the choice (`pinned` and a `release-label`): the customer order. -->
        <template v-if="pinned && releaseLabel">
          <v-list-item data-testid="price-release" @click="release">
            <template #prepend>
              <v-icon size="small" color="grey">mdi-autorenew</v-icon>
            </template>
            <v-list-item-title>{{ releaseLabel }}</v-list-item-title>
            <template v-if="resolvedPrice !== undefined" #append>
              <span class="text-body-2 font-weight-medium ml-4">{{ fmt(resolvedPrice) }}</span>
            </template>
          </v-list-item>
          <v-divider />
        </template>
        <v-list-item
          v-for="opt in listed"
          :key="opt.key"
          :active="opt.key === activeKey"
          :data-price-key="opt.key"
          @click="pick(opt)"
        >
          <template #prepend>
            <v-icon size="small" :color="typeColor(opt.type)">{{ typeIcon(opt.type) }}</v-icon>
          </template>
          <v-list-item-title>{{ priceOptionLabel(opt, $t, $i18n.locale) }}</v-list-item-title>
          <template #append>
            <span class="text-body-2 font-weight-medium ml-4">{{ fmt(opt.price) }}</span>
          </template>
        </v-list-item>
        <v-list-item v-if="!listed.length" disabled>
          <v-list-item-title class="text-medium-emphasis">{{ $t('invoicing.noPrices') }}</v-list-item-title>
        </v-list-item>
      </template>
    </v-list>
  </v-menu>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { fetchPriceOptions, formatPriceItem, priceOptionLabel, type PriceOption } from '../composables/usePriceOptions'

const props = withDefaults(defineProps<{
  productId?: string
  contactId?: string
  quantity?: number
  orgUrl: string
  currency?: string
  /** `compact` where the column has no room to give: the order trees, whose price column holds the button and a figure. */
  density?: 'default' | 'comfortable' | 'compact'
  /** The line's price was chosen and is kept as chosen: the button says so. The customer order's lines. */
  pinned?: boolean
  /** What the button says (its title) while `pinned`. */
  pinnedTitle?: string
  /** With `pinned`: the menu's first entry, which gives the choice back (`release`). */
  releaseLabel?: string
  /** What the button and its menu are called instead of "Select price": a stock movement's „Цена на изписване". */
  label?: string
  /**
   * Prices of the caller's own, listed before the article's: a stock movement's cost figures (the average cost where
   * the goods leave from, the purchase price), which `/pricing/options` does not offer. Read each time the menu opens.
   */
  extraOptions?: () => Promise<PriceOption[]>
  /**
   * Mark the option at this price instead of the customer's resolved one: a stock movement has no customer, and what
   * it shows is the price its line already carries. The first option at that price is marked.
   */
  activePrice?: number
}>(), { currency: 'EUR', quantity: 1 })

const emit = defineEmits<{
  'select': [option: PriceOption]
  /** The choice is given back. `price` is what the customer resolves to now, when the list knows it. */
  'release': [price: number | undefined]
}>()

const options = ref<PriceOption[]>([])
const extras = ref<PriceOption[]>([])
const resolvedKey = ref('')
const loading = ref(false)

/** The price the customer resolves to now: the option the list marks. */
const resolvedPrice = computed(() => options.value.find((o) => o.key === resolvedKey.value)?.price)

/** What the menu lists: the caller's own prices first, then the article's. */
const listed = computed(() => [...extras.value, ...options.value])

/** The option the menu marks: the one at `activePrice` when the caller names one, else the customer's resolved one. */
const activeKey = computed(() => {
  if (props.activePrice === undefined || props.activePrice === null) return resolvedKey.value
  const at = Number(props.activePrice)
  return listed.value.find((o) => Math.abs(o.price - at) < 1e-9)?.key ?? ''
})

async function onOpen(open: boolean) {
  if (!open || !props.productId) return
  loading.value = true
  try {
    // all=true: every named price incl. the display-only Цена tier slots.
    const [res, own] = await Promise.all([
      fetchPriceOptions(props.orgUrl, props.productId, props.contactId, props.quantity, true),
      props.extraOptions
        ? props.extraOptions().catch(() => /* the screen's own figures are extras: the article's prices still list */ [] as PriceOption[])
        : Promise.resolve([] as PriceOption[]),
    ])
    options.value = res.options
    resolvedKey.value = res.resolvedKey
    extras.value = own
  } catch {
    options.value = []
    extras.value = []
  } finally {
    loading.value = false
  }
}

function pick(opt: PriceOption) {
  emit('select', opt)
}

function release() {
  emit('release', resolvedPrice.value)
}

function fmt(price: number) {
  return formatPriceItem({ key: '', name: '', price, type: 'base' }, props.currency).split(' — ')[0] + ' ' + (props.currency || '')
}

function typeIcon(type?: string) {
  return { base: 'mdi-tag-outline', tag: 'mdi-label', contact: 'mdi-account', category: 'mdi-shape', tier: 'mdi-stairs', cost: 'mdi-warehouse' }[type || ''] || 'mdi-currency-usd'
}
function typeColor(type?: string) {
  return { base: 'grey', tag: 'blue', contact: 'green', category: 'orange', tier: 'purple', cost: 'teal' }[type || ''] || 'grey'
}
</script>
