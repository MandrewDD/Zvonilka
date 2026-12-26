using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;

namespace Zvonilka;

public partial class MainWindow : Window
{
    private readonly Preferences options = Preferences.Load();
    private readonly Sound sound;
    private readonly DispatcherTimer tick = new() { Interval = TimeSpan.FromMilliseconds(90) };
    private readonly DispatcherTimer meterTick = new() { Interval = TimeSpan.FromMilliseconds(40) };
    private readonly Stopwatch clock = new();
    private CancellationTokenSource? session;
    private Conference? call;
    private bool closing, installing, settings, capturing, selecting, leaving, copied;
    private bool checking;
    private int test;
    private DateTime testEnd, noticeUntil;
    private string notice = "";
    private Participant[]? shown;
    private Guid[] shownParents = Array.Empty<Guid>();
    private readonly List<Action> indicators = new();

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);

    private static void DarkFrame(Window window)
    {
        window.SourceInitialized += (_, _) =>
        {
            var handle = new WindowInteropHelper(window).Handle;
            int enabled = 1;
            if (DwmSetWindowAttribute(handle, 20, ref enabled, sizeof(int)) != 0)
                DwmSetWindowAttribute(handle, 19, ref enabled, sizeof(int));
            int square = 1;
            DwmSetWindowAttribute(handle, 33, ref square, sizeof(int));
        };
    }


    public MainWindow()
    {
        sound = new Sound(options);
        InitializeComponent();
        DarkFrame(this);
        UserName.Text = options.Name;
        Radio.IsChecked = options.Radio;
        Filters.IsChecked = options.Filters;
        Gain.IsChecked = options.Gain;
        Internet.IsChecked = options.Internet;
        Forward.IsChecked = options.AllowForwarding;
        Hotkey.Content = options.KeyName;
        Build.Content = "v" + Updater.Current;
        TurnFirst.Visibility = Show(TurnRoute.Enabled);
        StateChanged += (_, _) =>
        {
            Root.Margin = WindowState == WindowState.Maximized ? new Thickness(8) : new Thickness(0);
            MaxButton.Content = WindowState == WindowState.Maximized ? "\uE923" : "\uE922";
        };
        tick.Tick += (_, _) => Refresh();
        meterTick.Tick += (_, _) =>
        {
            if (!settings && WindowState != WindowState.Minimized)
                foreach (var refresh in indicators) refresh();
        };
        Deactivated += (_, _) => { if (capturing) CancelKey(); };
        Closing += (_, e) =>
        {
            if (installing) { e.Cancel = true; return; }
            if (session != null)
            {
                e.Cancel = true; closing = true;
                _ = Leave();
                return;
            }
            SaveOptions();
            tick.Stop();
            sound.Dispose();
        };
        tick.Start();
    }

    private void MinClick(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;
    private void MaxClick(object sender, RoutedEventArgs e) => WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
    private void CloseClick(object sender, RoutedEventArgs e) => Close();
    private void LicensesClick(object sender, RoutedEventArgs e)
    {
        using var text = new StreamReader(typeof(App).Assembly.GetManifestResourceStream("Zvonilka.THIRD-PARTY-NOTICES.txt"));
        var dialog = new Window
        {
            Owner = this,
            Title = "Лицензии библиотек",
            Width = 620,
            Height = 470,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new TextBox
            {
                Text = text.ReadToEnd(),
                IsReadOnly = true,
                TextWrapping = TextWrapping.Wrap,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                Background = Background,
                Foreground = Foreground,
                Padding = new Thickness(16)
            }
        };
        DarkFrame(dialog);
        dialog.ShowDialog();
    }


    private void SaveOptions()
    {
        options.Name = UserName.Text.Trim();
        if (!options.Save()) Status.Text = "Не удалось сохранить настройки.";
    }
    private static Visibility Show(bool on) => on ? Visibility.Visible : Visibility.Collapsed;
    private void Page()
    {
        Home.Visibility = Show(!settings && session == null);
        Calling.Visibility = Show(!settings && session != null);
        Settings.Visibility = Show(settings);
        Internet.IsEnabled = session == null;
        Forward.IsEnabled = session == null && options.Internet;
        TurnFirst.IsEnabled = session == null && options.Internet;
        NetworkCheck.IsEnabled = session == null && !checking;
    }
    private async void NetworkClick(object sender, RoutedEventArgs e)
    {
        if (session != null || checking) return;
        checking = true;
        StopTest();
        TestInput.IsEnabled = TestOutput.IsEnabled = false;
        NetworkCheck.IsEnabled = false;
        Home.IsEnabled = false;
        ReportHint.Text = "Проверяем сеть… До 36 секунд.";
        try
        {
            ReportHint.Text = await Task.Run(NetworkTest.Run)
                ? "WebSocket передал данные в обе стороны. Подробности в отчёте."
                : "Тест WebSocket не пройден. Подробности в отчёте.";
        }
        catch (Exception ex)
        {
            NetworkLog.Add(NetworkLog.Error(ex));
            ReportHint.Text = "Не удалось завершить проверку.";
        }
        finally
        {
            checking = false;
            TestInput.IsEnabled = TestOutput.IsEnabled = true;
            Home.IsEnabled = NetworkCheck.IsEnabled = true;
            Status.Text = "";
        }
    }

    private void ReportClick(object sender, RoutedEventArgs e)
    {
        string report = NetworkLog.Report();
        if (report.Length == 0) { ReportHint.Text = "Сначала совершите звонок или проверьте сеть."; return; }
        try
        {
            Clipboard.SetText(report + (call == null ? "" : Environment.NewLine + call.AudioStats));
            ReportHint.Text = "Отчёт скопирован.";
        }
        catch (ExternalException) { ReportHint.Text = "Буфер обмена занят. Попробуйте ещё раз."; }
    }
    private void SettingsClick(object sender, RoutedEventArgs e)
    {
        if (installing) return;
        CancelKey();
        StopTest();
        settings = !settings;
        if (checking && !settings) Status.Text = "Идёт проверка сети…";
        if (settings)
        {
            selecting = true;
            Fill(Inputs, true, options.Input);
            Fill(Outputs, false, options.Output);
            selecting = false;
        }
        else SaveOptions();
        Page();
        Refresh();
    }
    private static void Fill(ComboBox list, bool mic, string selected)
    {
        var devices = DeviceChoice.List(mic);
        list.ItemsSource = devices;
        list.SelectedItem = devices.FirstOrDefault(d => d.Id == selected) ?? devices[0];
    }
    private void DeviceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (selecting || ((ComboBox)sender).SelectedItem is not DeviceChoice choice) return;
        StopTest();
        if (sender == Inputs) options.Input = choice.Id; else options.Output = choice.Id;
        sound.CloseDevices();
        SaveOptions();
    }
    private void RadioClick(object sender, RoutedEventArgs e)
    {
        options.Radio = Radio.IsChecked == true;
        Keyboard.ClearFocus();
        SaveOptions();
        Refresh();
    }
    private void OptionClick(object sender, RoutedEventArgs e)
    {
        options.Filters = Filters.IsChecked == true;
        options.Gain = Gain.IsChecked == true;
        options.Internet = Internet.IsChecked == true;
        options.AllowForwarding = Forward.IsChecked == true;
        Forward.IsEnabled = session == null && options.Internet;
        TurnFirst.IsEnabled = session == null && options.Internet;
        SaveOptions();
    }
    private void HotkeyClick(object sender, RoutedEventArgs e)
    {
        if (capturing) { CancelKey(); return; }
        capturing = true;
        sound.Blocked = true;
        Hotkey.Content = "…";
        KeyHint.Text = "Нажмите новую клавишу. Esc — отмена.";
    }
    private void CancelKey()
    {
        capturing = false;
        sound.Blocked = leaving || test != 0;
        Hotkey.Content = options.KeyName;
        KeyHint.Text = "Для замены нажмите на клавишу справа.";
    }
    private void OnKey(object sender, KeyEventArgs e)
    {
        var key = e.Key == Key.System ? e.SystemKey : e.Key;
        if (capturing)
        {
            e.Handled = true;
            if (key == Key.Escape) { CancelKey(); return; }
            if (key is Key.LWin or Key.RWin or Key.Tab or Key.System or Key.None || e.IsRepeat) return;
            int code = KeyInterop.VirtualKeyFromKey(key);
            if (code <= 0 || code >= 255) return;
            options.KeyCode = code;
            CancelKey();
            Keyboard.ClearFocus();
            SaveOptions();
        }
        else if (settings && key == Key.Escape && !Inputs.IsDropDownOpen && !Outputs.IsDropDownOpen)
        { e.Handled = true; SettingsClick(sender, e); }
        else if (!settings && session != null && options.Radio && KeyInterop.VirtualKeyFromKey(key) == options.KeyCode)
            e.Handled = true;
    }
    private void TestClick(object sender, RoutedEventArgs e)
    {
        int next = sender == TestInput ? 1 : 2;
        if (test == next) { StopTest(); return; }
        CancelKey();
        test = next;
        sound.Blocked = true;
        testEnd = DateTime.UtcNow.AddSeconds(test == 1 ? 6 : 1.2);
        TestInput.Content = test == 1 ? "■  Стоп" : "▶  Проверить";
        TestOutput.Content = test == 2 ? "■  Стоп" : "▶  Проверить";
        Refresh();
    }
    private void StopTest()
    {
        if (test != 0) sound.CloseDevices();
        test = 0; Level.Value = 0;
        sound.Blocked = leaving || capturing;
        TestInput.Content = TestOutput.Content = "▶  Проверить";
        DeviceHint.Text = "";
    }

    private void MicClick(object sender, RoutedEventArgs e)
    {
        sound.Mute = !sound.Mute;
        if (sound.Mute) call?.SetMuted(true);
        Refresh();
    }
    private void SpeakerClick(object sender, RoutedEventArgs e)
    {
        if (call != null) call.Deafened = !call.Deafened;
        Refresh();
    }
    private void AudioButtons(Conference room)
    {
        bool live = options.Radio && !room.Me.Muted && room.HasListeners;
        MicPanel.Background = sound.Mute ? (Brush)FindResource("Off") : live ? Brushes.DimGray : (Brush)FindResource("Panel");
        Mic.Foreground = sound.Mute ? Brushes.LightSalmon : Brushes.WhiteSmoke;
        MicSlash.Visibility = Show(sound.Mute);
        MicLabel.Text = sound.Mute ? "Микрофон выкл." : options.Radio ? (live ? "Вы говорите" : "Микрофон") : "Микрофон вкл.";
        Radio.Content = "Режим рации" + (options.Radio ? " · " + options.KeyName : "");
        Speaker.Background = (Brush)FindResource(room.Deafened ? "Off" : "Panel");
        Speaker.Content = room.Deafened ? "\uE74F" : "\uE767";
        Speaker.ToolTip = room.Deafened ? "Включить звук" : "Выключить звук";
    }

    private void Notice(string text)
    {
        notice = text;
        noticeUntil = DateTime.UtcNow.AddSeconds(3);
    }
    private void CopyClick(object sender, RoutedEventArgs e) => CopyInvitation();
    private void CopyInvitation()
    {
        if (call?.Invite is not Offer offer) return;
        try
        {
            Clipboard.SetText(GroupNetwork.Link(offer));
            CopyLabel.Text = "Скопировано";
            Notice("Ссылка скопирована");
        }
        catch (ExternalException) { Notice("Буфер занят. Нажмите на название комнаты ещё раз."); }
    }

    private void Refresh()
    {
        if (session == null && !settings && test == 0) return;
        if (test != 0 && DateTime.UtcNow >= testEnd) StopTest();
        sound.Update(leaving ? null : call, test == 1, test == 2);
        if (settings)
        {
            Level.Value = test == 1 ? sound.Level : 0;
            DeviceHint.Text = sound.Warning.Length > 0 ? sound.Warning : test == 1 ? "Говорите в микрофон. Индикатор показывает громкость." :
                test == 2 ? "Воспроизводится тестовый сигнал." : call?.HasListeners == true ? call.Routes + "\n" + call.AudioStats : "";
            DeviceHint.Visibility = Show(DeviceHint.Text.Length != 0);
        }
        var c = call;
        if (c == null) return;
        if (c.Hosting && !copied && c.Invite != null)
        {
            copied = true;
            CopyInvitation();
        }
        if (settings) return;
        Copy.IsEnabled = c.Invite != null && c.HostName.Length > 0;
        RoomName.Text = c.HostName.Length == 0 ? "Вход в комнату…" : c.HostName + " Room";
        if (DateTime.UtcNow >= noticeUntil) CopyLabel.Text = "Ссылка";
        var people = c.People;
        bool rebuild = shown != people;
        for (int i = 0; !rebuild && i < people.Length; i++)
            rebuild = shownParents[i] != people[i].Channel.Via;
        if (rebuild)
        {
            Members.Children.Clear();
            indicators.Clear();
            shownParents = people.Select(p => p.Channel.Via).ToArray();
            var added = new bool[people.Length];
            void Add(int slot)
            {
                if (added[slot]) return;
                added[slot] = true;
                var person = people[slot];
                Members.Children.Add(MakeMember(person, person == c.Me, slot));
            }
            for (int i = 0; i < people.Length; i++)
            {
                if (shownParents[i] != Guid.Empty) continue;
                Add(i);
                for (int j = 0; j < people.Length; j++)
                    if (shownParents[j] == people[i].Id) Add(j);
            }
            for (int i = 0; i < people.Length; i++) Add(i);
            foreach (var refresh in indicators) refresh();
            shown = people;
        }
        WaitNote.Text = people.Length > 1 ? "" : c.Hosting && c.Invite != null ? "Ждём участников…" : "";
        Duration.Text = c.Elapsed.ToString(@"hh\:mm\:ss");
        string condition = c.Status.Length > 0 ? c.Status :
            !c.Hosting && c.HasListeners && c.Me.Channel != RouteInfo.Unknown ? "На связи · " + c.Me.Channel.Text :
            c.Hosting && options.Internet && c.Waiting == 0 && clock.Elapsed.TotalSeconds > 8 ? "Прямой вход · проверяем резерв" :
            people.Length > 1 ? "На связи" : "Комната открыта";
        CallStatus.Text = leaving ? "Выходим…" : DateTime.UtcNow < noticeUntil ? notice :
            sound.Warning.Length > 0 ? sound.Warning : condition;
        CallStatus.ToolTip = c.HasListeners
            ? c.Routes + "\n" + c.AudioStats
            : c.Waiting > 0 ? "Резерв Cloudflare доступен" : condition;
        Signal.Opacity = c.Connected && c.Invite != null ? 1 : .35;
        AudioButtons(c);
    }
    private async void HostClick(object sender, RoutedEventArgs e) => await StartAsync(null);
    private async void JoinClick(object sender, RoutedEventArgs e)
    {
        try { await StartAsync(GroupNetwork.Parse(Clipboard.GetText())); }
        catch (FormatException ex) { Status.Text = ex.Message; }
        catch (ExternalException) { Status.Text = "Буфер обмена занят. Повторите попытку."; }
    }
    private async Task StartAsync(Offer? offer)
    {
        if (session != null || checking) return;
        NetworkLog.Start(offer == null ? "host" : "guest");
        ReportHint.Text = "";
        SaveOptions();
        using var current = new CancellationTokenSource();
        TurnRoute.PreferTurn = options.Internet && TurnFirst.IsChecked == true;
        session = current;
        using var active = new Conference(options.Name, offer == null) { AllowForwarding = options.AllowForwarding };
        call = active;
        copied = false; End.IsEnabled = true; leaving = false;
        sound.Blocked = false;
        Status.Text = "";
        clock.Restart();
        noticeUntil = DateTime.MinValue;
        meterTick.Start();
        Page(); Refresh();
        try
        {
            await Task.Run(() => active.Run(offer, options.Internet, current.Token));
            if (!leaving) Status.Text = active.Status;
        }
        catch (Exception ex)
        {
            if (!leaving) Status.Text = ex switch
            {
                SocketException { SocketErrorCode: SocketError.AddressAlreadyInUse } => "Порт 45831 занят. Закройте другую комнату.",
                InvalidOperationException => "Проверьте подключение к сети.",
                _ => "Не удалось установить связь. Проверьте сеть и повторите попытку."
            };
        }
        finally
        {
            NetworkLog.Add(active.AudioStats);
            meterTick.Stop();
            sound.CloseDevices();
            call = null; session = null;
            shown = null; indicators.Clear(); Members.Children.Clear();
            leaving = false; settings = false; StopTest(); CancelKey();
            Page();
            if (closing) Close();
        }
    }
    private async void EndClick(object sender, RoutedEventArgs e) => await Leave();
    private async Task Leave()
    {
        var current = session;
        if (current == null || leaving) return;
        leaving = true;
        End.IsEnabled = false;
        sound.Blocked = true;
        sound.CloseDevices();
        if (call != null) await call.Leave();
        if (current == session) await Task.Run(() => current.Cancel());
    }

    private async void UpdateClick(object sender, RoutedEventArgs e)
    {
        Update.IsEnabled = Home.IsEnabled = Gear.IsEnabled = false;
        Status.Text = "Проверяем обновления на GitHub…";
        try
        {
            var next = await Updater.LatestAsync();
            if (!IsVisible) return;
            if (next.Version <= Updater.Current)
            {
                Status.Text = "Установлена последняя версия " + Updater.Current;
                return;
            }
            Status.Text = "Доступна версия " + next.Version;
            if (MessageBox.Show(this, $"Установить версию {next.Version} с GitHub? Звонилка перезапустится.",
                "Обновление Звонилки", MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return;
            installing = true;
            Status.Text = "Скачиваем и проверяем обновление…";
            await Updater.InstallAsync(next);
            installing = false;
            Close();
        }
        catch (Exception ex)
        {
            Status.Text = ex switch
            {
                InvalidDataException => "Файл не прошёл проверку. Установка отменена.",
                System.Net.Http.HttpRequestException => "GitHub недоступен. Повторите проверку позже.",
                TaskCanceledException => "GitHub не ответил вовремя. Повторите проверку.",
                System.Runtime.Serialization.SerializationException => "Не удалось прочитать сведения о версии на GitHub.",
                UnauthorizedAccessException or IOException => "Нет доступа к файлу. Перенесите Звонилку в доступную для записи папку.",
                _ => "Не удалось обновить приложение. Проверьте доступ к GitHub и повторите позже."
            };
        }
        finally { installing = false; Update.IsEnabled = Home.IsEnabled = Gear.IsEnabled = true; }
    }
}
