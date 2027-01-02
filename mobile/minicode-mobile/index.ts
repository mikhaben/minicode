import { registerRootComponent } from 'expo';
import './src/app/runtime';
import './src/app/splash';

import App from './App';
import { defineWidgetTasks } from './src/widgets/background';

defineWidgetTasks();

registerRootComponent(App);
