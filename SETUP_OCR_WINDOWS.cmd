@echo off
setlocal
chcp 65001 >nul
echo.
echo Asterism OCR ships with the application itself.
echo No Python version change or standalone OCR installation is required.
echo.
echo To CREATE a portable build, run PACKAGE_WINDOWS_EGUI.cmd -Full.
echo To USE the app, extract the entire Asterism Windows Full ZIP from release.
echo Keep Asterism.exe and the ocr folder together.
echo.
echo This old setup command no longer installs or modifies Python.
pause
exit /b 0
