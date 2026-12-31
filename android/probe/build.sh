#!/usr/bin/env bash
# Builds the test app without Gradle. Needs a JDK (17+) and, in $SDK, the Android 37 platform,
# build-tools 37.0.0 and Shizuku's api, provider, aidl and shared 13.1.5 jars in shizuku/.
set -euo pipefail
cd "$(dirname "$0")"
SDK=${SDK:-D:/Android/Sdk}
JAVA_HOME=${JAVA_HOME:-"C:/Program Files/Eclipse Adoptium/jdk-21.0.13.10002-hotspot"}
export JAVA_HOME PATH="$(cygpath -u "$JAVA_HOME")/bin:$PATH"
JAR=$SDK/platforms/android-37.0/android.jar; BT=$SDK/build-tools/37.0.0
LIBS=("$SDK"/shizuku/{api,provider,aidl,shared}.jar)
rm -rf out && mkdir -p out/classes out/dex
"$BT/aapt2" link -I "$JAR" -A assets --manifest AndroidManifest.xml -o out/base.apk
javac -Xlint:all,-options,-classfile,-serial -encoding UTF-8 --release 17 -cp "$JAR;$(IFS=';'; echo "${LIBS[*]}")" -d out/classes src/io/soundstage/probe/*.java
java -cp out/classes io.soundstage.probe.SonyFrame
java -cp out/classes io.soundstage.probe.HeadReport
java -cp out/classes io.soundstage.probe.LogText
java -cp out/classes io.soundstage.probe.Renderer assets/ears.bin
java -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 --min-api 33 --lib "$JAR" --output out/dex $(find out/classes -name '*.class') "${LIBS[@]}"
(cd out/dex && jar uf ../base.apk classes*.dex)
"$BT/zipalign" -f 4 out/base.apk out/aligned.apk
# A throwaway key for test installs only; it stays out of git.
[ -f debug.keystore ] || keytool -genkeypair -keystore debug.keystore -storepass android -alias debug -keyalg RSA -keysize 2048 -validity 3650 -dname "CN=Soundstage test" 2>/dev/null
java -jar "$BT/lib/apksigner.jar" sign --ks debug.keystore --ks-pass pass:android --out out/soundstage-head-tracker.apk out/aligned.apk
java -jar "$BT/lib/apksigner.jar" verify out/soundstage-head-tracker.apk && ls -l out/soundstage-head-tracker.apk
