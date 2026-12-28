import './theme.css'
import dots from './fonts/Dots-LICENSE.txt?url&no-inline'
import noto from './fonts/OFL.txt?url&no-inline'

for (const href of [dots, noto]) {
  document.head.append(Object.assign(document.createElement('link'), { rel: 'license', href }))
}

export const icons = {
  close: 'M5 5l14 14M5 19L19 5',
  add: 'M4 12h16M12 4v16',
  remove: 'M4 12h16',
  back: 'M20 12H4m8-8-8 8 8 8',
  next: 'M4 12h16m-8-8 8 8-8 8',
  check: 'M4 12l5 5L20 6',
  menu: 'M4 6h16M4 12h16M4 18h16',
  clock: 'M12 6v6l4 2M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0',
}
