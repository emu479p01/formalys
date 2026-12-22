/**
 * Single source of truth for report layout geometry, units, alignment, snapping,
 * and printable-area diagnostics.
 * Matches `src/meta/report_layout.rs` and Emu `reportLayout.ts` exactly so the
 * visual designer and the PDF engine (P8) place every element identically.
 */

export const PAGE_POINTS = Object.freeze({
  A3: Object.freeze([842, 1191]),
  A4: Object.freeze([595, 842]),
  A5: Object.freeze([420, 595]),
  Letter: Object.freeze([612, 792]),
  Legal: Object.freeze([612, 1008]),
});

export const DEFAULT_MARGINS = Object.freeze([40, 40, 40, 40]);

export const REPORT_UNITS = Object.freeze(['px', 'cm', 'in', 'pt']);

export const DEFAULT_PAGE_SIZE = 'A4';
export const DEFAULT_CUSTOM_WIDTH = 595;
export const DEFAULT_CUSTOM_HEIGHT = 842;

export function pointsPerUnit(unit = 'pt') {
  if (unit === 'in') return 72;
  if (unit === 'cm') return 72 / 2.54;
  if (unit === 'px') return 0.75;
  return 1;
}

export function pointsToUnit(points, unit = 'pt') {
  return Number(points) / pointsPerUnit(unit);
}

export function unitToPoints(value, unit = 'pt') {
  return Number(value) * pointsPerUnit(unit);
}

/**
 * Returns `[widthPt, heightPt]` for a report `page` object.
 * Mirrors `report_page_dimensions` in `src/meta/report_layout.rs`.
 */
export function reportPageDimensions(page) {
  const size = typeof page?.size === 'string' && page.size ? page.size : DEFAULT_PAGE_SIZE;
  let width;
  let height;
  if (size === 'Custom') {
    width = Number.isFinite(Number(page?.width)) ? Number(page.width) : DEFAULT_CUSTOM_WIDTH;
    height = Number.isFinite(Number(page?.height)) ? Number(page.height) : DEFAULT_CUSTOM_HEIGHT;
  } else {
    const dims = PAGE_POINTS[size] || PAGE_POINTS.A4;
    width = dims[0];
    height = dims[1];
  }
  if (page?.orientation === 'landscape') {
    return [height, width];
  }
  return [width, height];
}

/**
 * Returns page dimensions, normalized margins `[top, right, bottom, left]`,
 * and usable printable dimensions in points.
 */
export function reportUsableArea(page) {
  const [pageWidth, pageHeight] = reportPageDimensions(page);
  const raw = Array.isArray(page?.margins) ? page.margins : DEFAULT_MARGINS;
  const m = (i) => {
    const v = Number(raw[i]);
    return Number.isFinite(v) ? v : DEFAULT_MARGINS[i];
  };
  const margins = [m(0), m(1), m(2), m(3)];
  const usableWidth = pageWidth - margins[1] - margins[3];
  const usableHeight = pageHeight - margins[0] - margins[2];
  return { pageWidth, pageHeight, margins, usableWidth, usableHeight };
}

/**
 * Canvas width matching Emu `reportCanvasWidth`.
 */
export function reportCanvasWidth(page) {
  const { usableWidth } = reportUsableArea(page);
  return Math.max(240, usableWidth);
}

/**
 * Snap a point value to the nearest grid step when step > 0.
 */
export function snapValue(value, step) {
  const v = Number(value);
  if (!Number.isFinite(v)) return 0;
  const s = Number(step);
  if (!Number.isFinite(s) || s <= 0) return roundPt(v);
  return roundPt(Math.round(v / s) * s);
}

export function roundPt(value) {
  return Math.round(Number(value) * 100) / 100;
}

/**
 * Clamp an element's geometry to non-negative bounds inside a band.
 */
export function clampElementToBand(elem, usableWidth, bandHeight) {
  const width = Math.max(0, roundPt(Math.min(Number(elem.width) || 0, Math.max(0, usableWidth))));
  const height = Math.max(0, roundPt(Math.min(Number(elem.height) || 0, Math.max(0, bandHeight))));
  const x = Math.max(0, roundPt(Math.min(Number(elem.x) || 0, Math.max(0, usableWidth - width))));
  const y = Math.max(0, roundPt(Math.min(Number(elem.y) || 0, Math.max(0, bandHeight - height))));
  return { x, y, width, height };
}

/**
 * Align one or more elements within the usable width / selection bounds.
 * Modes: 'left' | 'center' | 'right' | 'top' | 'middle' | 'bottom'
 * Mutates only the coordinate property (`x` or `y`) on each element.
 */
export function alignElements(elements, mode, usableWidth = 0) {
  if (!Array.isArray(elements) || elements.length === 0) return;
  if (elements.length === 1) {
    const el = elements[0];
    if (mode === 'left') el.x = 0;
    else if (mode === 'center' && usableWidth > 0) el.x = Math.max(0, roundPt((usableWidth - (el.width || 0)) / 2));
    else if (mode === 'right' && usableWidth > 0) el.x = Math.max(0, roundPt(usableWidth - (el.width || 0)));
    else if (mode === 'top') el.y = 0;
    return;
  }

  const minX = Math.min(...elements.map((e) => Number(e.x) || 0));
  const maxX = Math.max(...elements.map((e) => (Number(e.x) || 0) + (Number(e.width) || 0)));
  const minY = Math.min(...elements.map((e) => Number(e.y) || 0));
  const maxY = Math.max(...elements.map((e) => (Number(e.y) || 0) + (Number(e.height) || 0)));

  for (const el of elements) {
    const w = Number(el.width) || 0;
    const h = Number(el.height) || 0;
    if (mode === 'left') el.x = roundPt(minX);
    else if (mode === 'center') el.x = roundPt((minX + maxX - w) / 2);
    else if (mode === 'right') el.x = roundPt(maxX - w);
    else if (mode === 'top') el.y = roundPt(minY);
    else if (mode === 'middle') el.y = roundPt((minY + maxY - h) / 2);
    else if (mode === 'bottom') el.y = roundPt(maxY - h);
  }
}

function asFiniteNumber(val) {
  if (typeof val === 'number') return Number.isFinite(val) ? val : NaN;
  return NaN;
}

/**
 * Printable-area diagnostics matching `validate_report_layout` in `src/meta/report_layout.rs`.
 * Layout v2 treats printable-area overflow as `error`; earlier layouts emit `warning`.
 */
export function validateReportLayout(report) {
  const strict = report?.layoutVersion === 2;
  const severity = strict ? 'error' : 'warning';
  const diagnostics = [];
  const add = (path, code, message, alwaysError = false) => {
    diagnostics.push({
      path,
      code,
      message,
      severity: alwaysError ? 'error' : severity,
    });
  };

  const page = report?.page;
  const { pageWidth, pageHeight } = reportUsableArea(page);
  const margins = Array.isArray(page?.margins) ? page.margins : [...DEFAULT_MARGINS];

  if (page?.size === 'Custom') {
    const w = asFiniteNumber(page.width);
    const h = asFiniteNumber(page.height);
    if (!(w > 0) || !(h > 0)) {
      add('/page', 'custom_size', 'Custom paper requires positive width and height', true);
    }
  }

  margins.forEach((value, index) => {
    const num = asFiniteNumber(value);
    if (!Number.isFinite(num) || num < 0) {
      add(`/page/margins/${index}`, 'negative_margin', 'Margins must be non-negative', true);
    }
  });

  const m = (index) => {
    const v = asFiniteNumber(margins[index]);
    return Number.isFinite(v) ? v : 40;
  };
  const usableWidth = pageWidth - m(1) - m(3);
  const usableHeight = pageHeight - m(0) - m(2);
  if (usableWidth <= 0 || usableHeight <= 0) {
    add('/page/margins', 'no_usable_area', 'Margins leave no printable page area', true);
  }

  const assets = Array.isArray(report?.assets) ? report.assets : [];

  const validateBands = (bands, path, pageBands) => {
    let reserved = 0;
    (bands || []).forEach((band, bandIndex) => {
      const bandPath = `${path}/${bandIndex}`;
      const height = asFiniteNumber(band?.height);
      if (!Number.isFinite(height) || height < 0) {
        add(`${bandPath}/height`, 'negative_band', 'Band height must be non-negative', true);
      }
      const kind = band?.kind || '';
      if (pageBands && ['header', 'footer', 'pageHeader', 'pageFooter'].includes(kind)) {
        reserved += Math.max(0, Number.isFinite(height) ? height : 0);
      }
      (band?.elements || []).forEach((element, elementIndex) => {
        const elementPath = `${bandPath}/elements/${elementIndex}`;
        const x = asFiniteNumber(element?.x);
        const y = asFiniteNumber(element?.y);
        const w = asFiniteNumber(element?.width);
        const eh = asFiniteNumber(element?.height);
        if (![x, y, w, eh].every((v) => Number.isFinite(v) && v >= 0)) {
          add(elementPath, 'negative_geometry', 'Element position and size must be finite and non-negative', true);
        }
        if (x + w > usableWidth + 0.01) {
          add(elementPath, 'element_width', `Element exceeds usable page width (${usableWidth.toFixed(2)}pt)`);
        }
        if (y + eh > height + 0.01) {
          add(elementPath, 'element_height', `Element exceeds its ${kind} band (${(Number.isFinite(height) ? height : 0).toFixed(2)}pt)`);
        }
        if (element?.type === 'image') {
          const img = element.image;
          if (!img) {
            add(`${elementPath}/image`, 'image_source', 'Image element requires an asset or attachment source', true);
          } else if (
            img.source === 'asset' &&
            (!img.assetId || !assets.some((a) => a?.id === img.assetId))
          ) {
            add(`${elementPath}/image/assetId`, 'image_asset', 'Image asset is missing', true);
          } else if (
            img.source === 'attachment' &&
            !img.attachmentIdField &&
            !img.attachmentName
          ) {
            add(`${elementPath}/image`, 'image_attachment', 'Attachment image requires attachmentIdField or attachmentName', true);
          }
        }
      });

      if (band?.layout === 'tablix' && band?.tablix) {
        const explicitWidth = (band.tablix.columns || []).reduce(
          (sum, col) => sum + (Number.isFinite(Number(col?.width)) ? Number(col.width) : 0),
          0,
        );
        if (explicitWidth > usableWidth + 0.01) {
          add(
            `${bandPath}/tablix/columns`,
            'tablix_width',
            `Tablix columns exceed usable page width (${usableWidth.toFixed(2)}pt)`,
          );
        }
      }
    });
    return reserved;
  };

  const reserved = validateBands(report?.bands, '/bands', true);
  if (reserved > usableHeight + 0.01) {
    add(
      '/bands',
      'page_bands_height',
      `Header and footer exceed usable page height (${usableHeight.toFixed(2)}pt)`,
    );
  }

  (report?.lineSources || []).forEach((line, index) => {
    validateBands(line?.bands, `/lineSources/${index}/bands`, false);
  });

  return diagnostics;
}
