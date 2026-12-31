const spanishTitles: Readonly<Record<string, string>> = {
  Overview: 'Resumen',
  Networks: 'Redes',
  // @personal-begin
  Search: 'Buscar',
  // @personal-end
  Downloads: 'Descargas',
  'Whole PC': 'Todo el equipo',
  'Other apps': 'Otras aplicaciones',
  Settings: 'Configuración',
}

export function desktopLanguage(value: string | undefined): 'en' | 'es' {
  return value === 'es' ? 'es' : 'en'
}

export function pageTitle(english: string, language: 'en' | 'es'): string {
  return language === 'es' && Object.hasOwn(spanishTitles, english) ? spanishTitles[english] : english
}
