# ملخص توافق (`CoreDesk Engine`) مع (`rustyfiles`)

تاريخ هذا الملخص: 2026-12-16

هذا الملف ملخص عملي لجلسة فحص التوافق بين (`CoreDesk Engine`) و(`rustyfiles`)، حتى يمكن متابعة العمل في جلسة أخرى بدون إعادة التحليل من الصفر.

## المسارات المهمة

### مشروع (`CoreDesk Engine`)

```text
E:\Project\CoreDesk-Engine\CoreDesk-Engine
```

### التنفيذ الحالي الذي يعمل من المشروع

```text
E:\Project\CoreDesk-Engine\CoreDesk-Engine\target\release\coredesk.exe
```

### مصدر (`rustyfiles`) الذي تمت مراجعته

```text
E:\Project\PC-SETAP\rustyfiles-v1.2.2
```

### تثبيت (`rustyfiles`) على الجهاز

```text
C:\Users\yahya\AppData\Local\rustyfiles\current\rustyfiles.exe
```

### إعدادات (`rustyfiles`)

```text
C:\Users\yahya\AppData\Roaming\rustyfiles\settings.toml
```

### إعدادات (`CoreDesk Engine`)

```text
C:\Users\yahya\AppData\Roaming\CoreDeskEngine\config.json
```

## الحالة الحالية على الجهاز

- (`CoreDesk Engine`) يعمل، ومعه (`coredesk-watchdog.exe`).
- (`rustyfiles`) لم يُفتح بعد كنافذة رئيسية؛ القيم في إعداداته ما زالت (`first_start_ms = 0`) و(`starts = 0`).
- تسجيل (`rustyfiles`) كمدير ملفات افتراضي غير موجود حاليًا.
- الخيار (`catch_explorer_windows`) مطفأ حاليًا.
- الخيار (`dock_enabled`) مطفأ حاليًا.
- استبدال (`shell`) غير مفعل.
- استبدال نوافذ (`Open/Save`) مسجل وفعّال الآن، لذلك أي استدعاء قياسي لـ(`FileOpenDialog`) أو (`FileSaveDialog`) في (`CoreDesk Engine`) سيمر عبر (`rustyfiles`).
- إعدادات (`CoreDesk Engine`) الحالية تتضمن تنسيق (`taskbarStyle`) و(`startMenuStyle`) و(`notificationCenterStyle`) بالقيمة (`"macOS Tahoe Midnight"`)، وتأثير (`feEffect = "blur"`).

## الخلاصة التنفيذية

لا يوجد تعارض قاتل في الوضع الحالي. يمكن تشغيل البرنامجين معًا إذا كان (`rustyfiles`) مدير ملفات فقط، وكان (`Dock`) واستبدال (`shell`) فيه مطفأين.

التعارض الحقيقي الكبير يبدأ إذا فعّل المستخدم (`rustyfiles Dock`) أو استبدال (`shell`)، لأن هذه الميزات تتولى سطح المكتب وشريط المهام وزر (`Win`) و(`Alt+Tab`) والإشعارات ومركز التحكم، بينما (`CoreDesk Engine`) مبني على تخصيص هذه المكونات نفسها داخل (`Explorer`) ومضيفات ويندوز.

## نقاط التداخل أو التعارض التي تم التوصل إليها

### 1. نوافذ (`Open/Save`) — تداخل موجود الآن

الملفات المعنية في (`CoreDesk Engine`):

```text
crates\platform\src\filedialog.rs
```

البرنامج يستخدم (`CoCreateInstance`) مع (`FileOpenDialog`) و(`FileSaveDialog`) لاستيراد الثيمات وتصديرها واختيار الفيديو والمجلدات. لذلك ستظهر نوافذ (`rustyfiles`) بدل نوافذ ويندوز تلقائيًا.

هذا ليس كسرًا تقنيًا بحد ذاته، لأن (`CoreDesk Engine`) يستخدم الخصائص القياسية فقط: الفلاتر، الامتداد الافتراضي، العنوان، واختيار مجلد أو ملف. تصميم (`rustyfiles_dialog.dll`) يدعم هذه الحالات ويعيد النتيجة عبر (`IShellItem`).

إذا ظهرت مشكلة عملية لاحقًا، الحل من جهة (`rustyfiles`) هو استثناء (`coredesk.exe`) من تطبيقات نوافذ (`rustyfiles`) حتى يبقى على نافذة ويندوز الأصلية.

### 2. فتح المجلدات بتشغيل (`explorer.exe`) صراحة — أهم تعارض سلوكي

أماكن في (`CoreDesk Engine`) تشغّل (`explorer.exe`) مباشرة:

```text
crates\app\src\app\settings.rs
```

- (`openConfigFolder`) حول الأسطر 1972-1987.
- (`openThemesFolder`) حول الأسطر 2032-2039.

```text
crates\app\src\app\welcome.rs
```

- (`open_styles_folder`) حول الأسطر 26-47.

```text
crates\app\src\app\menus.rs
```

- (`CMD_ITEM_LOCATION`) حول الأسطر 309-323، ويستخدم (`/select`).

عندما يصبح (`rustyfiles`) مدير الملفات الافتراضي ويفعّل التقاط نوافذ (`Explorer`)، سيحدث الآتي مع هذه الأماكن:

1. (`CoreDesk Engine`) يشغّل (`explorer.exe`).
2. تظهر نافذة (`Explorer`) لحظيًا.
3. (`rustyfiles`) يخفيها، ثم يغلقها بعد حوالي (`600ms`).
4. (`rustyfiles`) يفتح المكان نفسه داخل واجهته.

النتيجة: وميض، تأخير، وتجربة غير نظيفة. هذا ليس كسرًا، لكنه أهم شيء يجب إصلاحه للتوافق.

#### الإصلاح المقترح

- عند فتح مجلد فقط: استخدم (`ShellExecuteEx`) على المجلد بدل تشغيل (`explorer.exe`) صراحة.
- عند فتح مجلد مع تحديد ملف داخله: استخدم (`SHOpenFolderAndSelectItems`) بدل بناء أمر (`explorer.exe /select,...`).
- بهذا يحترم البرنامج مدير الملفات الافتراضي عند المستخدم، سواء كان (`Explorer`) أو (`rustyfiles`) أو مديرًا آخر.

### 3. تأثير (`File Explorer`) سيفقد معظم فائدته إذا صار (`rustyfiles`) هو الافتراضي

الملفات المعنية:

```text
crates\platform\src\file_explorer_styler.rs
```

البرنامج يبحث عن نوافذ (`CabinetWClass`) ويستخدمها كمراسي لتوصيل مادة (`ExplorerBlurMica`). إذا صار (`rustyfiles`) مدير الملفات الافتراضي، فمعظم نوافذ المجلدات لن تبقى نوافذ (`Explorer`) حقيقية، لذلك تأثير (`blur`) يصبح بلا فائدة تقريبًا في الاستخدام اليومي.

نقطة تقنية مهمة: (`rustyfiles`) يخفي نافذة (`Explorer`) بسرعة قبل إغلاقها، بينما فحص (`cabinet_windows`) في (`CoreDesk Engine`) لا يتحقق من كون النافذة مرئية. توجد لذلك فرصة محدودة لمعالجة نافذة عابرة سيتم إغلاقها أصلًا.

#### الإصلاح المقترح

- في (`cabinet_windows`) تجاهل النوافذ غير المرئية عبر (`IsWindowVisible`)، أو لا تعتبر النافذة مرساة إلا بعد بقائها مرئية لدورتين أو ثلاث دورات فحص.
- في الإعدادات، وضّح أن تأثير (`File Explorer`) يعمل فقط على نوافذ (`Explorer`) الحقيقية.
- إذا اكتشف البرنامج أن مدير ملفات خارجيًا هو الافتراضي، اعرض ملاحظة توافق أو اجعل تعطيل (`feEffect`) اختيارًا واضحًا.

### 4. إعادة تشغيل (`explorer.exe`) عند كل تشغيل بارد

الملف المعني:

```text
crates\app\src\app\mod.rs
```

حول الأسطر 1674-1682 يستدعي البرنامج (`request_shell_restart("cold boot")`) عند تشغيل النسخة الرئيسية.

هذا لا يكسر تسجيل (`rustyfiles`) كمدير ملفات افتراضي، لكنه قد يغلق نوافذ (`Explorer`) الحقيقية، ويسبب وميض سطح المكتب وشريط المهام، ويزيد التسابق أثناء تسجيل الدخول.

#### الإصلاح المقترح

اجعل إعادة تشغيل (`Explorer`) عند البدء مشروطة بحاجة فعلية أو بخيار troubleshooting، وليس سلوكًا افتراضيًا دائمًا إن أمكن.

### 5. (`rustyfiles Dock`) واستبدال (`shell`) — غير متوافقين عمليًا مع فكرة البرنامج

عند تفعيل (`dock_enabled`) في (`rustyfiles`)، يعمل معه نظام كامل يتضمن:

- سطح مكتب بديل.
- إخفاء شريط مهام ويندوز.
- اعتراض زر (`Win`).
- استبدال (`Alt+Tab`).
- استضافة أيقونات النظام.
- لوحة (`Start`) خاصة.
- إشعارات ومركز تحكم خاصين.

هذا يتصادم مع (`CoreDesk Engine`) لأنه يخصص ويحقن مكونات ويندوز نفسها:

- (`Shell_TrayWnd`) لشريط المهام.
- (`StartMenuExperienceHost.exe`) لقائمة ابدأ.
- (`ShellExperienceHost.exe`) أو (`ShellHost.exe`) للإشعارات ومركز التحكم.
- (`Progman`) أو (`WorkerW`) لسطح المكتب.

التوصية: لا تستخدم (`rustyfiles Dock`) أو استبدال (`shell`) مع (`CoreDesk Engine`). اختر برنامجًا واحدًا لامتلاك سطح المكتب وشريط المهام.

## أشياء لا يوجد بينها تعارض مهم

- (`DirectLook`) لا يبتلع المفاتيح؛ هو يراقب لوحة المفاتيح ويمرر الأحداث دائمًا.
- (`DirectLook`) يتجاهل (`Space`) إذا كان معه (`Ctrl`) أو (`Alt`) أو (`Win`) أو (`Shift`)، لذلك لا يتعارض مع اختصار (`peek`) الافتراضي في (`CoreDesk Engine`).
- (`CoreDesk Engine`) يستخدم (`RegisterHotKey`) وليس hook عالميًا لاختصاراته.
- فتح المجلدات من داخل الـ(`fences`) يمر عبر (`shell_execute`)، وهذا جيد؛ عندما يصبح (`rustyfiles`) الافتراضي سيفتح المجلد فيه بشكل طبيعي.
- تنسيق شريط المهام وقائمة ابدأ ومركز الإشعارات في (`CoreDesk Engine`) يمكن أن يعمل بجانب (`rustyfiles`) العادي، طالما لم يُفعّل (`Dock`) أو استبدال (`shell`).

## ترتيب التنفيذ المقترح للجلسة القادمة

1. إضافة helper في (`crates\platform\src\shell.rs`):
   - فتح مجلد عبر (`ShellExecuteEx`).
   - فتح مجلد وتحديد ملف عبر (`SHOpenFolderAndSelectItems`).
2. استبدال تشغيل (`explorer.exe`) الصريح في:
   - (`settings.rs`) / (`openConfigFolder`)
   - (`settings.rs`) / (`openThemesFolder`)
   - (`welcome.rs`) / (`open_styles_folder`)
   - (`menus.rs`) / (`CMD_ITEM_LOCATION`)
3. تعديل (`file_explorer_styler.rs`) بحيث لا يستخدم نوافذ (`CabinetWClass`) المخفية أو العابرة كمراسي حقن.
4. إضافة ملاحظة توافق في الإعدادات إذا كان مدير الملفات الافتراضي ليس (`Explorer`).
5. مراجعة سياسة إعادة تشغيل (`explorer.exe`) عند التشغيل البارد.

## خطة اختبار مقترحة بعد التعديل

1. قبل فتح (`rustyfiles`) كنافذة رئيسية: تحقق أن أزرار فتح المجلدات في (`CoreDesk Engine`) ما زالت تفتح (`Explorer`) طبيعيًا.
2. افتح (`rustyfiles`) كنافذة رئيسية حتى يصبح الافتراضي ويفعّل الالتقاط إذا لم يكن هناك مانع.
3. جرّب من (`CoreDesk Engine`):
   - فتح مجلد الإعدادات.
   - فتح مجلد الثيمات.
   - فتح مجلد (`Styles`).
   - فتح موقع ملف من قائمة عنصر.
   - فتح مجلد من داخل (`fence`).
4. النتيجة المطلوبة: لا تظهر نافذة (`Explorer`) ثم تختفي؛ يجب أن يفتح المكان مباشرة في (`rustyfiles`).
5. جرّب استيراد وتصدير ثيم (`.cde`) واختيار فيديو (`*.mp4`) للتأكد أن نوافذ (`rustyfiles`) ترجع المسارات بشكل صحيح.
6. جرّب اختصار (`peek`) الخاص بـ(`CoreDesk Engine`) و(`Space`) الخاص بـ(`DirectLook`) للتأكد من عدم تداخلهما.
7. أبقِ (`dock_enabled`) مطفأ في (`rustyfiles`) أثناء اختبارات التوافق العادية.
8. إذا احتجت اختبار عدم التوافق، اختبر (`Dock`) في بيئة منفصلة لأنه تعارض تصميمي وليس مجرد خطأ صغير.

## ملاحظة أخيرة

أفضل نموذج تعايش هو: (`rustyfiles`) كمدير ملفات ونافذة فتح/حفظ، و(`CoreDesk Engine`) كمحرك تخصيص سطح المكتب وشريط المهام. أما محاولة تشغيل بديلين لسطح المكتب وشريط المهام معًا فهي تعارض تصميمي، وليست مشكلة تُحل بتعديل صغير.
