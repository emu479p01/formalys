# Translate an app

[Documentation index](README.md)

People see an app in the language of their own account. You add the texts as a **translation** in the Designer, one per language, and the server uses them for menus, forms, lists, reports, views and charts.

## Contents

- [Add a translation](#add-a-translation)
- [Which text is shown](#which-text-is-shown)
- [Keys](#keys)
- [What stays in the stored language](#what-stays-in-the-stored-language)

## Add a translation

A translation belongs to an app and names a language and its texts:

```json
{
  "kind": "translation",
  "name": "sales_Spanish",
  "app": "sales",
  "model": "Base",
  "locale": "es",
  "resources": {
    "table.sales_Order.label": "Pedido",
    "table.sales_Order.field.total.label": "Importe total"
  }
}
```

The Designer warns about a key that matches nothing in the app, and about a key that two translations define. An app that depends on another app can translate that app too; the highest layer wins.

When someone changes their language, open pages follow without a reload. A form with unsaved input stays as it is until the person leaves it.

## Which text is shown

For each text the server looks for a translation in this order:

1. The exact language of the account, such as `es-MX`.
2. The language without its region, such as `es`.
3. The default language of the app.

Without one, the label stored in the app is shown. A column of a view or report, or a report parameter, that has no label of its own takes the translation or the label of its field.

## Keys

Words in capitals stand for a name or id in your app.

| Text | Key |
|---|---|
| App | `app.APP.label` |
| Menu, menu item | `menu.MENU.label`, `menu.MENU.item.ID.label` |
| Table, field | `table.TABLE.label`, `table.TABLE.field.FIELD.label` |
| List of values, value | `enum.ENUM.label`, `enum.ENUM.value.VALUE.label` |
| Form, group, button | `form.FORM.label`, `form.FORM.group.ID.label`, `form.FORM.action.ID.label` |
| Form lines, button on the lines | `form.FORM.line.ID.label`, `form.FORM.line.ID.action.ID.label` |
| Report, text in the layout | `report.REPORT.label`, `report.REPORT.element.ID.text` |
| Report column | `report.REPORT.column.FIELD.label` |
| Report line column | `report.REPORT.line.TABLE.column.FIELD.label` |
| Report parameter | `report.REPORT.parameter.FIELD.label` |
| From and To of a report range | `report.REPORT.parameter.FIELD.from.label`, `report.REPORT.parameter.FIELD.to.label` |
| View, view column | `view.VIEW.label`, `view.VIEW.column.NAME.label` |
| Chart, chart measure | `chart.CHART.label`, `chart.CHART.measure.FIELD.label` |
| Privilege, duty, role | `privilege.NAME.label`, `duty.NAME.label`, `role.NAME.label` |

A report range without `from` and `to` keys uses `report.REPORT.parameter.FIELD.label` for both. Keep `{sum:FIELD}` and `{page}` in a translated report text: they are filled in afterwards.

## What stays in the stored language

- The Designer, packages and AI proposals always show and save the stored labels.
- The column headings of table import and export files.
- The roles, duties and privileges in Settings.
- A chart on a form that has its own label there.
