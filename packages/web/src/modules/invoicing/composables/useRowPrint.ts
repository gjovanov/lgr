import { useI18n } from 'vue-i18n'
import { useSnackbar } from 'ui-shared/composables/useSnackbar'
import { useInvoicingExport, type CompanionDoc } from 'ui-shared/composables/useInvoicingExport'
import { useAppStore } from '../store/app.store'
import { readPrintSettings } from './print-settings'

/** A list row's companion documents (declaration of conformity, handover protocol): the ones it was given a number for. */
export interface RowCompanion {
  kind: CompanionDoc
  number: string
  /** The i18n key of its name: the link's title. */
  i18n: string
}

/**
 * The companion documents a row's document already has, in the Print dialog's order: each was numbered at its first
 * print (`certificateNumber`, `ppProtocolNumber`). One never printed is not listed: from a list, nothing is numbered.
 */
export function rowCompanions(item: { certificateNumber?: string | null; ppProtocolNumber?: string | null }): RowCompanion[] {
  const out: RowCompanion[] = []
  if (item.certificateNumber) out.push({ kind: 'certificate', number: item.certificateNumber, i18n: 'export.certificate' })
  if (item.ppProtocolNumber) out.push({ kind: 'ppprotocol', number: item.ppProtocolNumber, i18n: 'export.ppProtocol' })
  return out
}

/**
 * FR-22.24 — „Печат" in a list row: the document in one click, with the user's last print settings
 * — the very file the document form's „Печат" produces. A draft prints marked ЧЕРНОВА, without its
 * DRF- number (FR-22.18).
 */
export function useRowPrint() {
  const { t } = useI18n()
  const appStore = useAppStore()
  const { showSuccess, showError } = useSnackbar()
  const { loading: printing, exportOne } = useInvoicingExport(() => appStore.orgUrl())

  async function printRow(item: { _id: string; number?: string; invoiceNumber?: string }) {
    const s = readPrintSettings()
    try {
      await exportOne(item._id, item.number || item.invoiceNumber || item._id, s.format, s.mode, s.columns, appStore.locale)
      showSuccess(t('export.success'))
    } catch (e: any) {
      showError(e?.response?.data?.message || t('export.failed'))
    }
  }

  /**
   * One of a row's companion documents as a PDF, under the number it already carries: the same document every time,
   * named by that number. The number exists (`rowCompanions`), so this print allocates nothing.
   */
  async function printCompanion(item: { _id: string }, companion: RowCompanion) {
    try {
      await exportOne(item._id, companion.number, 'pdf', 'detailed', undefined, appStore.locale, companion.kind)
      showSuccess(t('export.success'))
    } catch (e: any) {
      showError(e?.response?.data?.message || t('export.failed'))
    }
  }

  return { printing, printRow, printCompanion }
}
