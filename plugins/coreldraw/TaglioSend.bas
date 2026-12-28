Attribute VB_Name = "TaglioSend"
' Sends the selection, or the current page if nothing is selected, from CorelDRAW to a running Taglio.
'
' NOT TESTED: written from CorelDRAW's public macro reference, without a CorelDRAW to try it in.
' Windows only. Taglio must be running with "Accept files from other programs" switched on.
' Nothing is cut or engraved by this macro.
Option Explicit

' Leave empty if Taglio is in its usual folder.
Private Const TAGLIO_EXE As String = ""

Public Sub SendToTaglio()
    Dim exe As String, file As String, code As Long
    Dim oldRange As Long, oldCurves As Boolean, saved As Boolean, problem As String

    If Documents.Count = 0 Then
        MsgBox "Open a drawing first.", vbExclamation, "Taglio"
        Exit Sub
    End If
    exe = FindTaglio()
    If exe = "" Then
        MsgBox "taglio.exe was not found. Enter its place at the top of the macro.", vbExclamation, "Taglio"
        Exit Sub
    End If

    ' Taglio reads the file after it has answered, so it stays in the temporary folder.
    file = Environ$("TEMP") & "\taglio-corel-" & Format$(Now, "yyyymmdd-hhnnss") & ".pdf"

    On Error GoTo Failed
    With ActiveDocument.PDFSettings
        oldRange = .PublishRange
        oldCurves = .TextAsCurves
        saved = True
        If ActiveSelectionRange.Count > 0 Then
            .PublishRange = pdfSelection
        Else
            .PublishRange = pdfCurrentPage
        End If
        .TextAsCurves = True
    End With
    ActiveDocument.PublishToPDF file
    code = CreateObject("WScript.Shell").Run("""" & exe & """ --send """ & file & """", 0, True)
    If code <> 0 Then
        problem = "Taglio did not take the drawing. Start it and switch on ""Accept files from other programs"" in its settings."
    End If
Restore:
    On Error Resume Next
    If saved Then
        ActiveDocument.PDFSettings.PublishRange = oldRange
        ActiveDocument.PDFSettings.TextAsCurves = oldCurves
    End If
    If problem <> "" Then MsgBox problem, vbExclamation, "Taglio"
    Exit Sub
Failed:
    problem = "The drawing could not be sent: " & Err.Description
    Resume Restore
End Sub

Private Function FindTaglio() As String
    Dim p As Variant
    For Each p In Array(TAGLIO_EXE, _
                        Environ$("LOCALAPPDATA") & "\Programs\Taglio\taglio.exe", _
                        Environ$("ProgramFiles") & "\Taglio\taglio.exe")
        If p <> "" Then
            If Dir$(p) <> "" Then
                FindTaglio = p
                Exit Function
            End If
        End If
    Next
End Function
